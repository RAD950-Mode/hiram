#!/usr/bin/env python3
"""Hiram Web Remote Bridge CLI — expose a USB-connected RT-950 Pro over hiramfirmware.org/remote/<uuid>.

Generates a private session UUID and 6-digit PIN on startup, connects outbound via TLS WebSocket
to the HiramFirmware.org Durable Object relay, streams live radio state (plus optional live USB
receive audio & 384-bin panafall), and executes remote browser commands across every Hiram mode.

Zero third-party WebSocket packages required (uses Python stdlib asyncio + ssl; only pyserial for USB).

Examples:
    # Full on-the-air remote control (TX enabled by default; requires antenna or 50-ohm dummy load):
    python3 tools/hiram_remote.py --port auto --audio --name "Shack RT-950"

    # Safe bench testing (TX capped at Flea 0V / DAC2=0V only):
    python3 tools/hiram_remote.py --port auto --audio --flea-only --name "Lab RT-950"

    # Monitoring-only listener (blocks all remote TX):
    python3 tools/hiram_remote.py --port auto --audio --rx-only

    # Fixed bookmarkable UUID & PIN:
    python3 tools/hiram_remote.py --port auto --session my-shack-uuid --pin 482917

    # Offline simulated demo mode (no radio required, for testing the Web Remote UI):
    python3 tools/hiram_remote.py --demo --flea-only
"""

from __future__ import annotations

from collections import deque
import argparse
import asyncio
import base64
import hashlib
import json
import math
import os
import re
import secrets
import signal
import socket
import ssl
import struct
import sys
import threading
import time
import traceback
import urllib.parse
import urllib.request
import uuid
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS_DIR))

PHASED_IQ = 0x67
WATERFALL_FRAME_TYPE = 0x01
AUDIO_FRAME_TYPE = 0x02
VOICE_TX_FRAME_TYPE = 0x03
WF_BINS = 384

AUX_MODES = {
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

HUB_KEYS = {
    "ssb": "1",
    "cw": "2",
    "ft8": "3",
    "js8call": "4",
    "js8": "4",
    "wspr": "5",
    "sat": "6",
    "aprs": "7",
    "rad950": "7",
    "digi": "8",
    "rtty": "8",
    "scatter": "9",
    "contest": "*",
    "phased": "#",
    "rfi": "VM",
    "lab": "SIDE2",
}

APRS_SCREEN_IDS = ("Aprs", "AprsSent", "AprsTraffic", "Map", "Msgs", "Compose", "QuickMsgs", "Contacts", "AutoReply", "SmartBeacon")
APRS_SYMS = ("Car", "Home", "Digi", "WX", "HT", "iGate", "Truck", "Boat")
APRS_MSG_STATES = ("unread", "read", "pending", "acked", "retrying", "failed", "rejected", "cancelled")
APRS_REGION_FREQ_MHZ = {
    0: 144.390,  # Unset / default NA
    1: 144.390,  # US
    2: 144.390,  # Canada
    3: 144.800,  # UK
    4: 144.800,  # Europe
    5: 145.175,  # Australia
    6: 144.575,  # New Zealand
    7: 144.640,  # Japan
    8: 144.390,  # Other
    9: 144.640,  # China
    10: 144.390, # Latin America
    11: 144.390, # Philippines
}
APRS_REC_LEN = 138
SETTINGS_REGION_OFFSET = 71
SETTINGS_APRS_MODE_OFFSET = 304
SETTINGS_FLAGS_OFFSET = 345
SETTINGS_APRS_FIXED_MASK = 0x08  # bit 3: 0 5 5 4 Position source (0=GPS, 1=Fixed)
SETTINGS_APRS_MUTE_OFFSET = 411
SETTINGS_TRACKER_OFFSET = 418


def _aprs_read_text(buf: bytes, off: int) -> tuple[str, int]:
    if off >= len(buf):
        return "", len(buf)
    n = buf[off]
    end = min(len(buf), off + 1 + n)
    return buf[off + 1 : end].decode("ascii", errors="replace"), end


def _parse_aprs_station(buf: bytes, off: int) -> tuple[dict[str, Any], int]:
    flags = buf[off]
    call, off = _aprs_read_text(buf, off + 1)
    sym_idx = buf[off] if off < len(buf) else 0
    off += 1
    sym_table, sym_code = "/", "["
    if flags & 8:
        if off + 2 <= len(buf):
            sym_table = chr(buf[off]) if 32 <= buf[off] < 127 else "/"
            sym_code = chr(buf[off + 1]) if 32 <= buf[off + 1] < 127 else "["
        off += 2
    ago_s, times = struct.unpack_from("<IH", buf, off)
    off += 6
    st: dict[str, Any] = {
        "call": call,
        "sym": APRS_SYMS[sym_idx] if sym_idx < len(APRS_SYMS) else str(sym_idx),
        "sym_idx": sym_idx,
        "sym_table": sym_table,
        "sym_code": sym_code,
        "ago_s": None if ago_s == 0xFFFFFFFF else int(ago_s),
        "times": int(times),
    }
    if flags & 1:
        lat_i, lon_i = struct.unpack_from("<ii", buf, off)
        off += 8
        st["lat"] = round(lat_i / 1e7, 6)
        st["lon"] = round(lon_i / 1e7, 6)
    if flags & 2:
        course, speed_kmh = struct.unpack_from("<HH", buf, off)
        off += 4
        st["course"] = int(course)
        st["speed_kmh"] = int(speed_kmh)
    if flags & 4:
        (alt_m,) = struct.unpack_from("<i", buf, off)
        off += 4
        st["alt_m"] = int(alt_m)
    via, off = _aprs_read_text(buf, off)
    comment, off = _aprs_read_text(buf, off)
    st["via"] = via
    st["comment"] = comment
    return st, off


def _parse_aprs_message(buf: bytes, off: int) -> tuple[dict[str, Any], int]:
    inbound, state_b, tries, ago_s = struct.unpack_from("<BBBI", buf, off)
    off += 7
    peer, off = _aprs_read_text(buf, off)
    text, off = _aprs_read_text(buf, off)
    st_name = APRS_MSG_STATES[state_b] if state_b < len(APRS_MSG_STATES) else str(state_b)
    return {
        "in": bool(inbound),
        "peer": peer,
        "text": text,
        "ago_s": None if ago_s == 0xFFFFFFFF else int(ago_s),
        "state": st_name,
        "state_code": int(state_b),
        "tries": int(tries),
    }, off


def _decode_aprs_cfg(rec: bytes) -> dict[str, Any]:
    if len(rec) < 25:
        return {}
    f5k_lo, beacon, power, path, digi, after_voice, ssid = struct.unpack_from("<HBBBBBB", rec, 0)
    f5k = f5k_lo | ((rec[129] << 16) if len(rec) > 129 else 0)
    custom_path = rec[8:24].split(b"\x00", 1)[0].decode("ascii", errors="ignore")
    fx25 = int(rec[24])
    cfg: dict[str, Any] = {
        "f5k": f5k,
        "freq_mhz": round(f5k * 0.005, 4) if f5k else 0.0,
        "beacon_mode": int(beacon & 0x7F),
        "beacon_paused": bool(beacon & 0x80),
        "power": int(power),
        "path": int(path),
        "custom_path": custom_path,
        "digipeater": bool(digi & 1),
        "digi_mycall": bool(digi & 2),
        "digi_wait_s": int((digi >> 4) & 7),
        "beacon_after_voice": bool(after_voice),
        "ssid": int(ssid),
        "fx25_tx": fx25,
    }
    if len(rec) >= 72:
        cfg["sound"] = int(rec[25])
        cfg["symbol"] = int(rec[26])
        cfg["txdelay"] = int(rec[27])
        cfg["tx_level"] = int(rec[28])
        cfg["comment"] = rec[29:69].split(b"\x00", 1)[0].decode("ascii", errors="ignore")
        cfg["ambiguity"] = int(rec[69])
        cfg["mic_e"] = int(rec[70])
        cfg["telemetry"] = bool(rec[71])
    if len(rec) >= 127:
        cfg["reply_on"] = bool(rec[72] & 1)
        cfg["reply_delay"] = int((rec[72] >> 4) & 3)
        cfg["reply_to"] = rec[73:82].split(b"\x00", 1)[0].decode("ascii", errors="ignore") or "*"
        cfg["reply_text"] = rec[82:127].split(b"\x00", 1)[0].decode("ascii", errors="ignore")
    if len(rec) >= 128:
        cfg["text_every"] = int(rec[127])
    if len(rec) >= 129:
        cfg["retries"] = int(rec[128])
    if len(rec) >= 138:
        cfg["smart_preset"] = int(rec[130] & 3)
        cfg["smart_custom"] = list(rec[131:138])
    return cfg


def _patch_aprs_cfg(rec: bytearray, patch: dict[str, Any]) -> None:
    if len(rec) < APRS_REC_LEN:
        rec.extend(b"\x00" * (APRS_REC_LEN - len(rec)))
    if "freq_mhz" in patch and patch["freq_mhz"] is not None:
        mhz_v = float(patch["freq_mhz"])
        f5k = 0 if mhz_v <= 0 else int(round(mhz_v / 0.005))
        struct.pack_into("<H", rec, 0, f5k & 0xFFFF)
        rec[129] = (f5k >> 16) & 0xFF
    elif "f5k" in patch and patch["f5k"] is not None:
        f5k = max(0, int(patch["f5k"]))
        struct.pack_into("<H", rec, 0, f5k & 0xFFFF)
        rec[129] = (f5k >> 16) & 0xFF
    if "beacon_mode" in patch and patch["beacon_mode"] is not None:
        paused = 0x80 if (patch.get("beacon_paused") if "beacon_paused" in patch else (rec[2] & 0x80)) else 0
        rec[2] = (max(0, min(17, int(patch["beacon_mode"]))) & 0x7F) | paused
    elif "beacon_paused" in patch and patch["beacon_paused"] is not None:
        rec[2] = (rec[2] & 0x7F) | (0x80 if patch["beacon_paused"] else 0)
    if "power" in patch and patch["power"] is not None:
        rec[3] = max(0, min(2, int(patch["power"])))
    if "custom_path" in patch and patch["custom_path"] is not None:
        cp = re.sub(r"[^A-Z0-9,\-]", "", str(patch["custom_path"]).strip().upper())[:16]
        rec[8:24] = cp.encode("ascii").ljust(16, b"\x00")
    if "path" in patch and patch["path"] is not None:
        rec[4] = max(0, min(5, int(patch["path"])))
    if any(k in patch for k in ("digipeater", "digi_mycall", "digi_wait_s")):
        d = rec[5]
        if "digipeater" in patch and patch["digipeater"] is not None:
            d = (d & ~1) | (1 if patch["digipeater"] else 0)
        if "digi_mycall" in patch and patch["digi_mycall"] is not None:
            d = (d & ~2) | (2 if patch["digi_mycall"] else 0)
        if "digi_wait_s" in patch and patch["digi_wait_s"] is not None:
            w = max(0, min(5, int(patch["digi_wait_s"])))
            d = (d & ~0x70) | (w << 4)
        rec[5] = d
    if "beacon_after_voice" in patch and patch["beacon_after_voice"] is not None:
        rec[6] = 1 if patch["beacon_after_voice"] else 0
    if "ssid" in patch and patch["ssid"] is not None:
        rec[7] = max(0, min(15, int(patch["ssid"])))
    if "fx25_tx" in patch and patch["fx25_tx"] is not None:
        v = int(patch["fx25_tx"])
        rec[24] = v if v in (0, 16, 32, 64) else 0
    if "sound" in patch and patch["sound"] is not None:
        rec[25] = max(0, min(20, int(patch["sound"])))
    if "symbol" in patch and patch["symbol"] is not None:
        rec[26] = max(0, min(9, int(patch["symbol"])))
    if "txdelay" in patch and patch["txdelay"] is not None:
        rec[27] = max(10, min(100, int(patch["txdelay"])))
    if "tx_level" in patch and patch["tx_level"] is not None:
        rec[28] = max(0, min(2, int(patch["tx_level"])))
    if "comment" in patch and patch["comment"] is not None:
        cm = "".join(ch for ch in str(patch["comment"]) if 32 <= ord(ch) <= 126)[:40]
        rec[29:69] = cm.encode("ascii").ljust(40, b"\x00")
    if "ambiguity" in patch and patch["ambiguity"] is not None:
        rec[69] = max(0, min(4, int(patch["ambiguity"])))
    if "mic_e" in patch and patch["mic_e"] is not None:
        rec[70] = max(0, min(7, int(patch["mic_e"])))
    if "telemetry" in patch and patch["telemetry"] is not None:
        rec[71] = 1 if patch["telemetry"] else 0
    if "reply_on" in patch or "reply_delay" in patch:
        r = rec[72]
        if "reply_on" in patch and patch["reply_on"] is not None:
            r = (r & ~1) | (1 if patch["reply_on"] else 0)
        if "reply_delay" in patch and patch["reply_delay"] is not None:
            r = (r & ~0x30) | ((max(0, min(3, int(patch["reply_delay"]))) & 3) << 4)
        rec[72] = r
    if "reply_to" in patch and patch["reply_to"] is not None:
        rt = re.sub(r"[^A-Z0-9\-*]", "", str(patch["reply_to"]).strip().upper())[:9] or "*"
        rec[73:82] = rt.encode("ascii").ljust(9, b"\x00")
    if "reply_text" in patch and patch["reply_text"] is not None:
        rx = "".join(ch for ch in str(patch["reply_text"]) if 32 <= ord(ch) <= 126)[:45]
        rec[82:127] = rx.encode("ascii").ljust(45, b"\x00")
    if "text_every" in patch and patch["text_every"] is not None:
        rec[127] = max(0, min(3, int(patch["text_every"])))
    if "retries" in patch and patch["retries"] is not None:
        rec[128] = max(0, min(4, int(patch["retries"])))
    if "smart_preset" in patch and patch["smart_preset"] is not None:
        rec[130] = max(0, min(3, int(patch["smart_preset"])))


def _make_demo_aprs() -> dict[str, Any]:
    return {
        "supported": True,
        "aprs_mode": True,
        "tracker": False,
        "aprs_mute": True,
        "aprs_fixed": False,
        "region": 0,
        "region_freq_mhz": 144.390,
        "effective_freq_mhz": 144.390,
        "unread": 1,
        "cfg": {
            "f5k": 0, "freq_mhz": 0.0, "beacon_mode": 5, "beacon_paused": False,
            "power": 1, "path": 2, "custom_path": "", "digipeater": False,
            "digi_mycall": False, "digi_wait_s": 0, "beacon_after_voice": False,
            "ssid": 7, "fx25_tx": 16, "sound": 3, "symbol": 0, "txdelay": 30,
            "tx_level": 1, "comment": "Hiram RT-950 Pro", "ambiguity": 0,
            "mic_e": 0, "telemetry": False, "reply_on": False, "reply_delay": 0,
            "reply_to": "*", "reply_text": "", "text_every": 0, "retries": 4,
            "smart_preset": 0,
        },
        "heard": [
            {"call": "W9DIG-1", "sym": "Digi", "sym_idx": 2, "sym_table": "/", "sym_code": "#", "ago_s": 18, "times": 14, "lat": 41.8924, "lon": -87.6340, "alt_m": 212, "via": "direct", "comment": "Downtown WIDE1-1 Fill-in Digi"},
            {"call": "K9MBL-9", "sym": "Car", "sym_idx": 0, "sym_table": "/", "sym_code": ">", "ago_s": 47, "times": 5, "lat": 41.8412, "lon": -87.7105, "course": 272, "speed_kmh": 88, "alt_m": 185, "via": "W9DIG-1*", "comment": "I-55 Westbound"},
            {"call": "N9WX-13", "sym": "WX", "sym_idx": 3, "sym_table": "/", "sym_code": "_", "ago_s": 135, "times": 9, "lat": 41.9481, "lon": -87.6553, "alt_m": 190, "via": "W9DIG-1*", "comment": "280/006g011t042r000p000h61b10182"},
            {"call": "AB9HT-7", "sym": "HT", "sym_idx": 4, "sym_table": "/", "sym_code": "[", "ago_s": 240, "times": 2, "lat": 41.8150, "lon": -87.5902, "alt_m": 182, "via": "direct", "comment": "RT-950 Pro Hiram FX.25"},
        ],
        "msgs": [
            {"in": True, "peer": "AB9HT-7", "text": "FB copy on 144.390 via FX.25! Welcome back APRS.", "ago_s": 95, "state": "unread", "state_code": 0, "tries": 0},
            {"in": False, "peer": "AB9HT-7", "text": "Testing Hiram Console APRS desk from NQ6N-7", "ago_s": 210, "state": "acked", "state_code": 3, "tries": 1},
            {"in": True, "peer": "K9MBL-9", "text": "Passing exit 282, 59 into W9DIG-1", "ago_s": 480, "state": "read", "state_code": 1, "tries": 0},
        ],
        "updated_at": int(time.time()),
    }

# Exact firmware band tables (in Hz) for 1-click direct band switching in Web Remote
SSB_BANDS = [
    ("160m", 1_900_000, 1_800_000, 2_000_000),
    ("80m", 3_850_000, 3_500_000, 4_000_000),
    ("60m", 5_357_000, 5_330_500, 5_405_000),
    ("40m", 7_185_000, 7_000_000, 7_300_000),
    ("20m", 14_230_000, 14_000_000, 14_350_000),
    ("17m", 18_130_000, 18_068_000, 18_168_000),
    ("15m", 21_280_000, 21_000_000, 21_450_000),
    ("12m", 24_940_000, 24_890_000, 24_990_000),
    ("10m", 28_400_000, 28_000_000, 29_700_000),
    ("6m", 50_125_000, 50_000_000, 54_000_000),
    ("2m", 144_200_000, 144_000_000, 148_000_000),
    ("70cm", 432_200_000, 420_000_000, 450_000_000),
]

CW_BANDS = [
    ("160m", 1_810_000, 1_800_000, 1_843_000),
    ("80m", 3_560_000, 3_500_000, 3_600_000),
    ("60m", 5_357_000, 5_330_000, 5_406_500),
    ("40m", 7_030_000, 7_000_000, 7_125_000),
    ("30m", 10_116_000, 10_100_000, 10_150_000),
    ("20m", 14_060_000, 14_000_000, 14_150_000),
    ("17m", 18_086_000, 18_068_000, 18_110_000),
    ("15m", 21_060_000, 21_000_000, 21_200_000),
    ("12m", 24_906_000, 24_890_000, 24_930_000),
    ("10m", 28_060_000, 28_000_000, 28_300_000),
    ("6m", 50_090_000, 50_000_000, 50_150_000),
    ("2m", 144_100_000, 144_000_000, 146_000_000),
    ("70cm", 432_100_000, 432_000_000, 438_000_000),
]

FT8_BANDS = [
    ("10m", 28_074_000),
    ("12m", 24_915_000),
    ("15m", 21_074_000),
    ("17m", 18_100_000),
    ("20m", 14_074_000),
    ("30m", 10_136_000),
    ("40m", 7_074_000),
    ("60m", 5_357_000),
    ("80m", 3_573_000),
    ("160m", 1_840_000),
    ("6m", 50_313_000),
    ("2m", 144_174_000),
    ("70cm", 432_174_000),
]

JS8_BANDS = [
    ("10m", 28_078_000),
    ("12m", 24_922_000),
    ("15m", 21_078_000),
    ("17m", 18_104_000),
    ("20m", 14_078_000),
    ("30m", 10_130_000),
    ("40m", 7_078_000),
    ("60m", 5_357_000),
    ("80m", 3_578_000),
    ("160m", 1_842_000),
    ("6m", 50_318_000),
    ("2m", 144_178_000),
    ("70cm", 432_178_000),
]

WSPR_BANDS = [
    ("10m", 28_124_600),
    ("12m", 24_924_600),
    ("15m", 21_094_600),
    ("17m", 18_104_600),
    ("20m", 14_095_600),
    ("30m", 10_138_700),
    ("40m", 7_038_600),
    ("60m", 5_287_200),
    ("80m", 3_568_600),
    ("160m", 1_836_600),
    ("6m", 50_293_000),
    ("2m", 144_489_000),
    ("70cm", 432_300_000),
]

WWV_PRESET_NAMES = [
    "WWV 10.000 MHz",
    "WWV 5.000 MHz",
    "WWV 15.000 MHz",
    "CHU 7.850 MHz",
    "CHU 3.330 MHz",
]

SCATTER_BANDS = [
    ("6m .260", 50_260_000),
    ("6m .280", 50_280_000),
    ("2m .150", 144_150_000),
    ("2m .360", 144_360_000),
    ("1.25m", 222_150_000),
    ("70cm", 432_150_000),
    ("10m", 28_195_000),
]

DIGI_BANDS = [
    ("17m", 18_104_000),
    ("15m", 21_140_000),
    ("12m", 24_919_000),
    ("10m", 28_180_000),
    ("6m", 50_318_000),
    ("2m", 144_170_000),
    ("70cm", 432_200_000),
]

_LAST_ERR_POST = 0.0
_LAST_ERR_KEY = ""
_LAST_ERR_KEY_AT = 0.0


def post_error_to_cf(base_url: str, session_id: str, mode: str, message: str, stack: str = "", context: dict[str, Any] | None = None) -> None:
    """Best-effort async-safe error reporter to Cloudflare `/api/remote/errors` (rate-limited + 5-min dedup)."""
    global _LAST_ERR_POST, _LAST_ERR_KEY, _LAST_ERR_KEY_AT
    now = time.monotonic()
    key = f"{mode}:{str(message)[:160]}"
    if key == _LAST_ERR_KEY and (now - _LAST_ERR_KEY_AT) < 300.0:
        return
    if now - _LAST_ERR_POST < 3.0:
        return
    _LAST_ERR_POST = now
    _LAST_ERR_KEY = key
    _LAST_ERR_KEY_AT = now
    payload = json.dumps({
        "source": "bridge",
        "session_id": session_id,
        "mode": mode,
        "level": "error",
        "message": str(message)[:500],
        "stack": str(stack)[:4000],
        "url": f"{base_url.rstrip('/')}/remote/{session_id}",
        "user_agent": f"hiram_remote.py Python/{sys.version.split()[0]}",
        "context": context or {},
    }).encode("utf-8")

    def _send() -> None:
        try:
            req = urllib.request.Request(
                f"{base_url.rstrip('/')}/api/remote/errors",
                data=payload,
                headers={"Content-Type": "application/json", "User-Agent": "hiram-remote-bridge/1.0"},
                method="POST",
            )
            with urllib.request.urlopen(req, timeout=5, context=build_ssl_context()):
                pass
        except Exception:
            pass

    threading.Thread(target=_send, daemon=True).start()


# Antenna-port calibrated RT-950 Pro CW/carrier TX power by band (Siglent SSA3021X, traces.json tx_power_cal)
# Index 0=Low, 1=Mid, 2=High -> (watts, dbm)
RT950_BAND_TX_POWER: dict[str, tuple[tuple[float, float], tuple[float, float], tuple[float, float]]] = {
    "17m":   ((0.24, 23.8), (0.58, 27.7), (0.84, 29.2)),
    "15m":   ((0.17, 22.2), (1.05, 30.2), (1.10, 30.4)),
    "12m":   ((0.16, 22.1), (0.85, 29.3), (1.38, 31.4)),
    "10m":   ((0.09, 19.5), (1.21, 30.8), (1.34, 31.3)),
    "6m":    ((0.0006, -2.0), (0.0008, -1.1), (0.0008, -0.7)),
    "2m":    ((3.95, 36.0), (5.49, 37.4), (5.97, 37.8)),
    "1.25m": ((0.54, 27.3), (0.54, 27.3), (0.54, 27.3)),
    "70cm":  ((2.45, 33.9), (4.85, 36.9), (4.92, 36.9)),
}
WSPR_DBM_STEPS = [0, 10, 17, 20, 23, 27, 30, 33, 37]


def clean_grid(raw: str) -> str:
    g = str(raw or "").strip().upper()
    if not g or g in ("----", "RR73", "R73", "RRR", "73"):
        return ""
    return g if re.match(r"^[A-R]{2}\d{2}([A-X]{2})?$", g) else ""


def lookup_band_tx_power(band_or_hz: Any, pwr_idx: int) -> tuple[float, float] | None:
    if isinstance(band_or_hz, (int, float)) and band_or_hz > 0:
        band = band_label_hz(int(band_or_hz)).lower()
    else:
        band = str(band_or_hz or "").strip().lower().split()[0] if str(band_or_hz or "").strip() else ""
    tbl = RT950_BAND_TX_POWER.get(band)
    if not tbl:
        return None
    idx = max(0, min(2, int(pwr_idx)))
    return tbl[idx]


def format_tx_power_label(band_or_hz: Any, pwr_idx: int) -> str:
    tier = ["Low", "Mid", "High"][max(0, min(2, int(pwr_idx)))]
    cal = lookup_band_tx_power(band_or_hz, pwr_idx)
    if not cal:
        return tier
    w, dbm = cal
    w_str = f"{w * 1000:.1f} mW" if w < 0.01 else (f"{round(w * 1000)} mW" if w < 0.1 else f"{w:.2f} W")
    b = band_label_hz(int(band_or_hz)) if isinstance(band_or_hz, (int, float)) and band_or_hz > 0 else str(band_or_hz or "")
    return f"{tier} ({w_str} / {dbm:+.1f} dBm{f' on {b}' if b else ''})"


def nearest_wspr_dbm_idx(target_dbm: float) -> int:
    return min(range(len(WSPR_DBM_STEPS)), key=lambda i: abs(WSPR_DBM_STEPS[i] - target_dbm))


def band_label_hz(freq_hz: int) -> str:
    if freq_hz <= 0:
        return ""
    if freq_hz < 2_500_000:
        return "160m"
    if freq_hz < 4_500_000:
        return "80m"
    if freq_hz < 6_000_000:
        return "60m"
    if freq_hz < 9_000_000:
        return "40m"
    if freq_hz < 12_000_000:
        return "30m"
    if freq_hz < 16_000_000:
        return "20m"
    if freq_hz < 20_000_000:
        return "17m"
    if freq_hz < 23_000_000:
        return "15m"
    if freq_hz < 26_500_000:
        return "12m"
    if freq_hz < 35_000_000:
        return "10m"
    if freq_hz < 80_000_000:
        return "6m"
    if freq_hz < 180_000_000:
        return "2m"
    if freq_hz < 300_000_000:
        return "1.25m"
    return "70cm"


# ==================== ZERO-DEPENDENCY RFC 6455 WEBSOCKET CLIENT ====================

def build_ssl_context() -> ssl.SSLContext:
    """Create a verified TLS context that trusts both system/certifi roots and any configured proxy CA."""
    base_ca: str | None = None
    try:
        import certifi  # noqa: PLC0415
        base_ca = certifi.where()
    except Exception:
        base_ca = None
    if not base_ca:
        for cand in (
            "/etc/ssl/cert.pem",
            "/etc/ssl/certs/ca-certificates.crt",
            "/opt/homebrew/etc/openssl@3/cert.pem",
            "/usr/local/etc/openssl@3/cert.pem",
        ):
            if os.path.exists(cand):
                base_ca = cand
                break
    ctx = ssl.create_default_context(cafile=base_ca) if base_ca else ssl.create_default_context()
    extra = os.environ.get("SSL_CERT_FILE") or os.environ.get("REQUESTS_CA_BUNDLE")
    if extra and os.path.exists(extra) and extra != base_ca:
        try:
            ctx.load_verify_locations(cafile=extra)
        except Exception:
            pass
    return ctx


class SimpleWsClient:
    """Minimal asyncio TLS WebSocket client using Python stdlib only (supports HTTPS_PROXY CONNECT)."""

    def __init__(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        self.reader = reader
        self.writer = writer
        self.closed = False
        self._write_lock = asyncio.Lock()

    @classmethod
    async def connect(cls, ws_url: str, headers: dict[str, str] | None = None) -> "SimpleWsClient":
        parsed = urllib.parse.urlparse(ws_url)
        use_tls = parsed.scheme == "wss"
        host = parsed.hostname or ""
        port = parsed.port or (443 if use_tls else 80)
        path = parsed.path or "/"
        if parsed.query:
            path += "?" + parsed.query

        ssl_ctx = build_ssl_context() if use_tls else None
        proxy_url = (
            os.environ.get("HTTPS_PROXY") or os.environ.get("https_proxy")
            if use_tls
            else os.environ.get("HTTP_PROXY") or os.environ.get("http_proxy")
        )
        if proxy_url and host not in ("127.0.0.1", "localhost", "::1"):
            pp = urllib.parse.urlparse(proxy_url)
            reader, writer = await asyncio.open_connection(pp.hostname or "127.0.0.1", pp.port or 8080)
            writer.write(f"CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n".encode("ascii"))
            await writer.drain()
            p_status = (await reader.readline()).decode("utf-8", errors="replace").strip()
            if " 200 " not in p_status:
                writer.close()
                raise RuntimeError(f"Proxy CONNECT failed: {p_status}")
            while True:
                line = await reader.readline()
                if not line or line in (b"\r\n", b"\n"):
                    break
            if use_tls and ssl_ctx is not None:
                await writer.start_tls(ssl_ctx, server_hostname=host)
        else:
            reader, writer = await asyncio.open_connection(
                host, port, ssl=ssl_ctx, server_hostname=host if use_tls else None
            )

        key = base64.b64encode(os.urandom(16)).decode("ascii")
        req_lines = [
            f"GET {path} HTTP/1.1",
            f"Host: {host}",
            "Upgrade: websocket",
            "Connection: Upgrade",
            f"Sec-WebSocket-Key: {key}",
            "Sec-WebSocket-Version: 13",
            "User-Agent: hiram-remote-cli/1.0",
        ]
        for k, v in (headers or {}).items():
            req_lines.append(f"{k}: {v}")
        req_lines.append("")
        req_lines.append("")
        writer.write("\r\n".join(req_lines).encode("utf-8"))
        await writer.drain()

        status_line = (await reader.readline()).decode("utf-8", errors="replace").strip()
        if " 101 " not in status_line:
            body_preview = ""
            try:
                while True:
                    line = await asyncio.wait_for(reader.readline(), timeout=2.0)
                    if not line or line in (b"\r\n", b"\n"):
                        break
                extra = await asyncio.wait_for(reader.read(512), timeout=1.0)
                body_preview = extra.decode("utf-8", errors="replace").strip()
            except Exception:
                pass
            writer.close()
            raise RuntimeError(f"WebSocket handshake failed: {status_line} {body_preview}")

        while True:
            line = await reader.readline()
            if not line or line in (b"\r\n", b"\n"):
                break
        return cls(reader, writer)

    async def _send_frame(self, opcode: int, payload: bytes) -> None:
        if self.closed:
            return
        mask_key = os.urandom(4)
        length = len(payload)
        header = bytearray([0x80 | (opcode & 0x0F)])
        if length < 126:
            header.append(0x80 | length)
        elif length < 65536:
            header.append(0x80 | 126)
            header.extend(struct.pack("!H", length))
        else:
            header.append(0x80 | 127)
            header.extend(struct.pack("!Q", length))
        header.extend(mask_key)
        masked = bytes(b ^ mask_key[i & 3] for i, b in enumerate(payload))
        async with self._write_lock:
            self.writer.write(bytes(header) + masked)
            await self.writer.drain()

    async def send_text(self, text: str) -> None:
        await self._send_frame(0x1, text.encode("utf-8"))

    async def send_binary(self, data: bytes) -> None:
        await self._send_frame(0x2, data)

    async def recv(self) -> str | bytes | None:
        chunks: list[bytes] = []
        frag_opcode = 0
        while True:
            hdr = await self.reader.readexactly(2)
            fin = bool(hdr[0] & 0x80)
            opcode = hdr[0] & 0x0F
            masked = bool(hdr[1] & 0x80)
            length = hdr[1] & 0x7F
            if length == 126:
                length = struct.unpack("!H", await self.reader.readexactly(2))[0]
            elif length == 127:
                length = struct.unpack("!Q", await self.reader.readexactly(8))[0]
            mask_key = await self.reader.readexactly(4) if masked else b""
            data = await self.reader.readexactly(length) if length else b""
            if masked:
                data = bytes(b ^ mask_key[i & 3] for i, b in enumerate(data))

            if opcode == 0x8:  # Close
                self.closed = True
                return None
            if opcode == 0x9:  # Ping
                await self._send_frame(0xA, data)
                continue
            if opcode == 0xA:  # Pong
                continue

            if opcode != 0x0:
                frag_opcode = opcode
                chunks = [data]
            else:
                chunks.append(data)

            if fin:
                full = b"".join(chunks)
                return full.decode("utf-8", errors="replace") if frag_opcode == 0x1 else full

    async def close(self) -> None:
        if not self.closed:
            self.closed = True
            try:
                await self._send_frame(0x8, b"")
            except Exception:
                pass
        try:
            self.writer.close()
        except Exception:
            pass


# ==================== RADIO ADAPTER (REAL USB OR DEMO) ====================

def parse_kv_line(line: str) -> dict[str, str]:
    out: dict[str, str] = {}
    for m in re.finditer(r'([A-Za-z0-9_]+)=(?:"([^"]*)"|(\S+))', line):
        out[m.group(1)] = m.group(2) if m.group(2) is not None else m.group(3)
    return out


_FFT_N = 1024
_FFT_BITREV = [int(f"{i:010b}"[::-1], 2) for i in range(_FFT_N)]
_FFT_HANN = [(0.5 * (1.0 - math.cos(2.0 * math.pi * i / (_FFT_N - 1)))) / 32768.0 for i in range(_FFT_N)]
_FFT_TWIDDLES: list[tuple[int, int, list[complex]]] = []
_sz = 2
while _sz <= _FFT_N:
    _half = _sz // 2
    _ang = -2.0 * math.pi / _sz
    _FFT_TWIDDLES.append((_sz, _half, [complex(math.cos(_ang * k), math.sin(_ang * k)) for k in range(_half)]))
    _sz <<= 1
_WF_INTERP = []
_WF_INTERP_3K = []
_WF_INTERP_4K = []
_WF_BIN_LO = 150.0 * _FFT_N / 12_000.0        # 12.80 (150 Hz)
_WF_BIN_SPAN = 2500.0 * _FFT_N / 12_000.0     # 213.3333 (150..2650 Hz)
_WF_BIN_SPAN_3K = 3000.0 * _FFT_N / 12_000.0  # 256.0000 (150..3150 Hz, 3.0 kHz FT8/JS8/FT4 default)
_WF_BIN_SPAN_4K = 4000.0 * _FFT_N / 12_000.0  # 341.3333 (150..4150 Hz, 4.0 kHz wide passband)
for _i in range(WF_BINS):
    _pos = _WF_BIN_LO + (_i / (WF_BINS - 1)) * _WF_BIN_SPAN
    _k0 = int(_pos)
    _WF_INTERP.append((_k0, min(_k0 + 1, _FFT_N // 2 - 1), _pos - _k0))
    _pos3 = _WF_BIN_LO + (_i / (WF_BINS - 1)) * _WF_BIN_SPAN_3K
    _k03 = int(_pos3)
    _WF_INTERP_3K.append((_k03, min(_k03 + 1, _FFT_N // 2 - 1), _pos3 - _k03))
    _pos4 = _WF_BIN_LO + (_i / (WF_BINS - 1)) * _WF_BIN_SPAN_4K
    _k04 = int(_pos4)
    _WF_INTERP_4K.append((_k04, min(_k04 + 1, _FFT_N // 2 - 1), _pos4 - _k04))


def fft_radix2_mag_db(samples: list[int], wf_marker: int = 1) -> bytes:
    """Precomputed 1024-point Hann-windowed radix-2 FFT -> 386-byte waterfall row.
    marker=1 -> 150–2650 Hz (standard SSB/2.2k), marker=3 -> 150–3150 Hz (3.0 kHz FT8/JS8),
    marker=2 -> 150–4150 Hz (4.0 kHz wide CW/Skimmer/FT8)."""
    n = _FFT_N
    if len(samples) < n:
        samples = samples + [0] * (n - len(samples))
    x = [0j] * n
    bitrev = _FFT_BITREV
    hann = _FFT_HANN
    for i in range(n):
        x[bitrev[i]] = complex(samples[i] * hann[i], 0.0)
    for size, half, tw in _FFT_TWIDDLES:
        for start in range(0, n, size):
            for k in range(half):
                u = x[start + k]
                v = x[start + k + half] * tw[k]
                x[start + k] = u + v
                x[start + k + half] = u - v
    out = bytearray(WF_BINS)
    norm = 1.0 / (n * 0.25)
    scale = 255.0 / 120.0
    log10 = math.log10
    if wf_marker == 2:
        interp = _WF_INTERP_4K
        marker = 2
    elif wf_marker == 3:
        interp = _WF_INTERP_3K
        marker = 3
    else:
        interp = _WF_INTERP
        marker = 1
    for i, (k0, k1, frac) in enumerate(interp):
        mag = (abs(x[k0]) * (1.0 - frac) + abs(x[k1]) * frac) * norm
        val = int((20.0 * log10(mag if mag > 1e-6 else 1e-6) + 120.0) * scale + 0.5)
        out[i] = 0 if val < 0 else (255 if val > 255 else val)
    return bytes([WATERFALL_FRAME_TYPE, marker]) + bytes(out)


class PskReporterUploader:
    """Standards-compliant PSKReporter IPFIX/UDP reporter (`report.pskreporter.info:4739`)."""

    HOST = "report.pskreporter.info"
    PORT = 4739
    PEN = 30351  # Philip Gladstone / PSKReporter Private Enterprise Number
    RX_TEMPLATE_ID = 0x9992
    TX_TEMPLATE_ID = 0x9993
    DEDUP_TTL_S = 300.0  # 5 min per (call, mode, band) etiquette

    def __init__(self, call: str = "", grid: str = "", software: str = "Hiram Remote 1.0") -> None:
        self.call = (call or "").strip().upper()
        self.grid = (grid or "").strip().upper()
        self.software = software
        self.enabled = False
        self.obs_id = secrets.randbits(32)
        self.seq = 0
        self.tx_packets = 0
        self.last_desc_ts = 0.0
        self.sent_count = 0
        self.last_sent_ts = 0
        self.last_err = ""
        self.lock = threading.Lock()
        self.queue: list[dict[str, Any]] = []
        self.dedup: dict[tuple[str, str, int], float] = {}

    @staticmethod
    def _vstr(text: str) -> bytes:
        b = text.encode("utf-8", errors="ignore")[:254]
        return bytes([len(b)]) + b

    @staticmethod
    def _pad4(data: bytes) -> bytes:
        rem = len(data) & 3
        return data if rem == 0 else data + b"\x00" * (4 - rem)

    def _build_rx_descriptor(self) -> bytes:
        body = struct.pack("!HHH", self.RX_TEMPLATE_ID, 3, 0)
        body += struct.pack("!HHI", 0x8002, 0xFFFF, self.PEN)  # receiverCallsign
        body += struct.pack("!HHI", 0x8004, 0xFFFF, self.PEN)  # receiverLocator
        body += struct.pack("!HHI", 0x8008, 0xFFFF, self.PEN)  # decodingSoftware
        body = self._pad4(body)
        return struct.pack("!HH", 0x0003, 4 + len(body)) + body

    def _build_tx_descriptor(self) -> bytes:
        body = struct.pack("!HH", self.TX_TEMPLATE_ID, 7)
        body += struct.pack("!HHI", 0x8001, 0xFFFF, self.PEN)  # senderCallsign
        body += struct.pack("!HHI", 0x8005, 4, self.PEN)       # frequency (Hz u32)
        body += struct.pack("!HHI", 0x8006, 1, self.PEN)       # sNR (dB i8)
        body += struct.pack("!HHI", 0x800A, 0xFFFF, self.PEN)  # mode
        body += struct.pack("!HHI", 0x8003, 0xFFFF, self.PEN)  # senderLocator
        body += struct.pack("!HHI", 0x800B, 1, self.PEN)       # informationSource (1=auto)
        body += struct.pack("!HH", 0x0096, 4)                  # flowStartSeconds (IANA)
        body = self._pad4(body)
        return struct.pack("!HH", 0x0002, 4 + len(body)) + body

    def _build_rx_data(self) -> bytes:
        body = self._vstr(self.call) + self._vstr(self.grid) + self._vstr(self.software)
        body = self._pad4(body)
        return struct.pack("!HH", self.RX_TEMPLATE_ID, 4 + len(body)) + body

    def _encode_spot_rec(self, sp: dict[str, Any]) -> bytes:
        call = str(sp.get("call") or "").strip().upper()[:16]
        freq = max(0, min(0xFFFFFFFF, int(sp.get("freq_hz") or 0)))
        snr = max(-128, min(127, int(round(float(sp.get("snr") or 0)))))
        mode = str(sp.get("mode") or "FT8").strip().upper()[:12]
        grid = str(sp.get("grid") or "").strip().upper()[:6]
        ts = int(sp.get("ts") or time.time())
        return (
            self._vstr(call)
            + struct.pack("!Ib", freq, snr)
            + self._vstr(mode)
            + self._vstr(grid)
            + struct.pack("!BI", 1, ts)
        )

    def build_datagram(self, spots: list[dict[str, Any]], include_descriptors: bool = True) -> bytes:
        payload = bytearray()
        if include_descriptors:
            payload += self._build_rx_descriptor()
            payload += self._build_tx_descriptor()
        payload += self._build_rx_data()
        if spots:
            tx_body = bytearray()
            for sp in spots:
                tx_body += self._encode_spot_rec(sp)
            tx_padded = self._pad4(bytes(tx_body))
            payload += struct.pack("!HH", self.TX_TEMPLATE_ID, 4 + len(tx_padded)) + tx_padded
        total_len = 16 + len(payload)
        hdr = struct.pack("!HHIII", 0x000A, total_len, int(time.time()), self.seq & 0xFFFFFFFF, self.obs_id)
        return hdr + bytes(payload)

    def enqueue(self, sp: dict[str, Any]) -> bool:
        if not self.enabled or not self.call or not self.grid:
            return False
        call = str(sp.get("call") or "").strip().upper()
        freq_hz = int(sp.get("freq_hz") or 0)
        mode = str(sp.get("mode") or "").strip().upper()
        if not call or len(call) < 3 or freq_hz < 100_000 or not mode:
            return False
        now = time.monotonic()
        band_mhz = freq_hz // 500_000
        key = (call, mode, band_mhz)
        with self.lock:
            # Prune stale dedup entries periodically
            if len(self.dedup) > 512:
                self.dedup = {k: t for k, t in self.dedup.items() if now - t < self.DEDUP_TTL_S}
            prev = self.dedup.get(key)
            if prev is not None and (now - prev) < self.DEDUP_TTL_S:
                return False
            self.dedup[key] = now
            self.queue.append(sp)
            return True

    def flush(self, force_all: bool = False) -> int:
        if not self.enabled or not self.call or not self.grid:
            return 0
        with self.lock:
            if not self.queue:
                return 0
            batch = self.queue[:]
            self.queue.clear()
        sent_total = 0
        try:
            sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            try:
                sock.settimeout(4.0)
                idx = 0
                while idx < len(batch):
                    chunk = batch[idx : idx + 20]
                    idx += 20
                    now = time.monotonic()
                    need_desc = self.tx_packets < 3 or (now - self.last_desc_ts) >= 900.0
                    pkt = self.build_datagram(chunk, include_descriptors=need_desc)
                    sock.sendto(pkt, (self.HOST, self.PORT))
                    self.seq = (self.seq + len(chunk)) & 0xFFFFFFFF
                    self.tx_packets += 1
                    if need_desc:
                        self.last_desc_ts = now
                    sent_total += len(chunk)
            finally:
                sock.close()
            with self.lock:
                self.sent_count += sent_total
                self.last_sent_ts = int(time.time())
                self.last_err = ""
        except Exception as exc:
            with self.lock:
                self.last_err = str(exc)[:80]
                # Requeue up to 100 spots so transient DNS/net hiccups recover cleanly
                self.queue = (batch + self.queue)[-100:]
            return 0
        return sent_total


class WsprNetUploader:
    """Async HTTP reporter to `https://wsprnet.org/post` for decoded WSPR-2 spots."""

    URL = "https://wsprnet.org/post"

    def __init__(self, call: str = "", grid: str = "") -> None:
        self.call = (call or "").strip().upper()
        self.grid = (grid or "").strip().upper()
        self.enabled = False
        self.sent_count = 0
        self.last_sent_ts = 0
        self.last_err = ""
        self.lock = threading.Lock()
        self.dedup: dict[tuple[str, str, int, int], float] = {}

    def submit(self, sp: dict[str, Any]) -> bool:
        if not self.enabled or not self.call or not self.grid:
            return False
        tcall = str(sp.get("call") or "").strip().upper()
        tgrid = str(sp.get("grid") or "").strip().upper()[:4]
        freq_hz = int(sp.get("freq_hz") or 0)
        dial_hz = int(sp.get("dial_hz") or (freq_hz - 1500))
        if not tcall or len(tcall) < 3 or not tgrid or freq_hz < 100_000:
            return False
        ts = int(sp.get("ts") or time.time())
        slot_2m = ts // 120
        key = (tcall, tgrid, freq_hz // 500_000, slot_2m)
        now = time.monotonic()
        with self.lock:
            if len(self.dedup) > 512:
                self.dedup = {k: t for k, t in self.dedup.items() if now - t < 600.0}
            if key in self.dedup:
                return False
            self.dedup[key] = now

        gmt = time.gmtime(ts)
        params = urllib.parse.urlencode({
            "function": "wspr",
            "rcall": self.call,
            "rgrid": self.grid[:6],
            "rqrg": f"{dial_hz / 1e6:.6f}",
            "date": time.strftime("%y%m%d", gmt),
            "time": time.strftime("%H%M", gmt),
            "sig": str(int(round(float(sp.get("snr") or -20)))),
            "dt": f"{float(sp.get('dt') or 0.0):.1f}",
            "drift": str(int(round(float(sp.get("drift") or 0)))),
            "tqrg": f"{freq_hz / 1e6:.6f}",
            "tcall": tcall,
            "tgrid": tgrid,
            "dbm": str(int(sp.get("dbm") if sp.get("dbm") is not None else 37)),
            "version": "Hiram1.0",
            "mode": "2",
        })
        url = f"{self.URL}?{params}"

        def _send() -> None:
            try:
                req = urllib.request.Request(url, headers={"User-Agent": "HiramRemote/1.0"})
                with urllib.request.urlopen(req, timeout=8.0) as resp:
                    resp.read(256)
                with self.lock:
                    self.sent_count += 1
                    self.last_sent_ts = int(time.time())
                    self.last_err = ""
            except Exception as exc:
                with self.lock:
                    self.last_err = str(exc)[:80]

        threading.Thread(target=_send, daemon=True).start()
        return True


class TelnetSkimmerServer:
    """Private RBN/AR-Cluster compatible Telnet DX spot server for N1MM+, RumLogNG, MacLoggerDX, etc."""

    def __init__(self, host: str, port: int, spotter_call: str = "HIRAM") -> None:
        self.host = host
        self.port = int(port)
        self.spotter_call = (spotter_call or "HIRAM").strip().upper()
        self.grid = ""
        self.current_freq_hz = 7_025_000
        self.passband_khz = 4.0
        self.server: asyncio.AbstractServer | None = None
        self.loop: asyncio.AbstractEventLoop | None = None
        self.clients: dict[asyncio.StreamWriter, dict[str, Any]] = {}
        self.history: deque[tuple[str, str]] = deque(maxlen=80)  # (mode, formatted_line)
        self.dedup: dict[tuple[str, str, int], float] = {}
        self.spots_emitted = 0

    def format_dx_line(self, sp: dict[str, Any]) -> str:
        spotter = f"{(self.spotter_call or 'HIRAM')[:9]}-#:"
        freq_khz = float(sp.get("freq_hz") or 0) / 1000.0
        call = str(sp.get("call") or "?").strip().upper()[:13]
        mode = str(sp.get("mode") or "CW").strip().upper()[:6]
        snr = int(round(float(sp.get("snr") or 0)))
        wpm = int(sp.get("wpm") or 0)
        comment = str(sp.get("comment") or "").strip().upper()
        ts = int(sp.get("ts") or time.time())
        utc = time.strftime("%H%M", time.gmtime(ts))
        if mode == "CW":
            info = f"CW    {snr:3d} dB  {wpm or 20:2d} WPM  {comment or 'CQ'}"
        elif mode == "RTTY":
            info = f"RTTY  {snr:3d} dB  45 BPS  {comment or 'CQ'}"
        else:
            extra = f" {comment}" if comment else (f" {sp.get('grid')}" if sp.get("grid") else "")
            info = f"{mode:<5s} {snr:3d} dB{extra}"
        return f"DX de {spotter:<11s} {freq_khz:8.1f}  {call:<14s} {info:<29s} {utc}Z"

    async def start(self) -> None:
        if self.port <= 0:
            return
        self.loop = asyncio.get_running_loop()
        self.server = await asyncio.start_server(self._handle_client, self.host, self.port)

    async def stop(self) -> None:
        for w in list(self.clients.keys()):
            try:
                w.close()
            except Exception:
                pass
        self.clients.clear()
        if self.server is not None:
            self.server.close()
            try:
                await self.server.wait_closed()
            except Exception:
                pass
            self.server = None

    def publish_threadsafe(self, sp: dict[str, Any]) -> bool:
        call = str(sp.get("call") or "").strip().upper()
        mode = str(sp.get("mode") or "CW").strip().upper()
        freq_hz = int(sp.get("freq_hz") or 0)
        if not call or freq_hz < 100_000:
            return False
        now = time.monotonic()
        key = (call, mode, freq_hz // 1000)
        if len(self.dedup) > 512:
            self.dedup = {k: t for k, t in self.dedup.items() if now - t < 180.0}
        prev = self.dedup.get(key)
        if prev is not None and (now - prev) < 180.0:
            return False
        self.dedup[key] = now
        line = self.format_dx_line(sp)
        self.history.append((mode, line))
        self.spots_emitted += 1
        if self.loop is not None and self.clients:
            self.loop.call_soon_threadsafe(self._broadcast_line, mode, line)
        return True

    def _broadcast_line(self, mode: str, line: str) -> None:
        payload = (line + "\r\n").encode("ascii", errors="replace")
        dead: list[asyncio.StreamWriter] = []
        for w, meta in list(self.clients.items()):
            flt = meta.get("mode", "ALL")
            if flt != "ALL" and flt != mode:
                continue
            try:
                w.write(payload)
            except Exception:
                dead.append(w)
        for w in dead:
            self.clients.pop(w, None)

    async def _handle_client(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        peer = writer.get_extra_info("peername")
        try:
            writer.write(
                f"Hiram Private Skimmer Cluster ({self.spotter_call or 'HIRAM'}-#)\r\n"
                f"Please enter your call: ".encode("ascii")
            )
            await writer.drain()
            raw = await asyncio.wait_for(reader.readline(), timeout=30.0)
            if not raw:
                return
            user_call = raw.decode("ascii", errors="ignore").strip().upper()[:16] or "GUEST"
            self.clients[writer] = {"call": user_call, "mode": "ALL", "peer": peer}
            writer.write(
                f"Hello {user_call}, connected to Hiram Skimmer ({self.spotter_call or 'HIRAM'}-#).\r\n"
                f"Commands: SH/DX [n], SET/MODE ALL|CW|RTTY|FT8|FT4|JS8|WSPR, HELP, BYE\r\n"
                f"{user_call} de {self.spotter_call or 'HIRAM'}-# >\r\n".encode("ascii")
            )
            # Replay recent spots immediately
            for _m, ln in list(self.history)[-10:]:
                writer.write((ln + "\r\n").encode("ascii", errors="replace"))
            await writer.drain()

            while True:
                line_b = await reader.readline()
                if not line_b:
                    break
                cmd = line_b.decode("ascii", errors="ignore").strip().upper()
                if not cmd:
                    continue
                if cmd in ("BYE", "QUIT", "EXIT", "Q"):
                    writer.write(b"73!\r\n")
                    await writer.drain()
                    break
                if cmd.startswith("SH/DX") or cmd.startswith("SHOW/DX"):
                    parts = cmd.split()
                    n = 15
                    if len(parts) > 1 and parts[1].isdigit():
                        n = max(1, min(50, int(parts[1])))
                    flt = self.clients[writer]["mode"]
                    rows = [ln for m, ln in self.history if flt == "ALL" or m == flt][-n:]
                    if not rows:
                        writer.write(b"No spots cached yet.\r\n")
                    else:
                        for ln in rows:
                            writer.write((ln + "\r\n").encode("ascii", errors="replace"))
                    await writer.drain()
                elif cmd.startswith("SET/MODE"):
                    parts = cmd.split()
                    m = parts[1] if len(parts) > 1 else "ALL"
                    self.clients[writer]["mode"] = m
                    writer.write(f"Mode filter set to {m}\r\n".encode("ascii"))
                    await writer.drain()
                elif cmd.startswith("SKIMMER/SETT"):
                    lo_khz = (self.current_freq_hz or 7_025_000) / 1000.0
                    hi_khz = lo_khz + (self.passband_khz or 4.0)
                    # RBN Aggregator / VE3NEA CW Skimmer Server compatible settings response
                    writer.write(
                        f"SETT: vlAggressive CQ {lo_khz:.1f}-{hi_khz:.1f}\r\n".encode("ascii")
                    )
                    await writer.drain()
                elif cmd.startswith("SKIMMER/VER"):
                    writer.write(b"Hiram Skimmer Server 1.0 (RBN Aggregator Compatible)\r\n")
                    await writer.drain()
                elif cmd.startswith("SKIMMER/STATUS") or cmd.startswith("SKIMMER/START") or cmd.startswith("SKIMMER/STOP") or cmd.startswith("SKIMMER/QSY"):
                    # Acknowledge VE3NEA / RBN Aggregator control & status frames silently (standard CW Skimmer behavior)
                    pass
                elif cmd in ("HELP", "?"):
                    writer.write(
                        b"Commands:\r\n"
                        b"  SH/DX [n]          Show last n spots\r\n"
                        b"  SET/MODE <MODE>    Filter ALL, CW, RTTY, FT8, FT4, JS8, WSPR, JT4, MSK144\r\n"
                        b"  SKIMMER/SETT       Query skimmer validation & active passband (RBN Aggregator)\r\n"
                        b"  BYE                Disconnect\r\n"
                    )
                    await writer.drain()
                else:
                    writer.write(f"Unknown command: {cmd} (type HELP)\r\n".encode("ascii"))
                    await writer.drain()
        except Exception:
            pass
        finally:
            self.clients.pop(writer, None)
            try:
                writer.close()
            except Exception:
                pass


class SpotHub:
    """Unified spot router feeding PSKReporter (UDP/IPFIX), WSPRnet (HTTP), and local Telnet cluster."""

    CALL_RE = re.compile(r"\b([A-Z0-9]{1,2}\d[A-Z]{1,4}(?:/[A-Z0-9]{1,4})?)\b")
    GRID_RE = re.compile(r"\b([A-R]{2}\d{2}(?:[A-X]{2})?)\b")

    def __init__(self, args: argparse.Namespace) -> None:
        self.pskr = PskReporterUploader(call=args.call or "", grid=args.grid or "")
        self.pskr.enabled = bool(getattr(args, "pskr", False))
        self.wsprnet = WsprNetUploader(call=args.call or "", grid=args.grid or "")
        self.wsprnet.enabled = bool(getattr(args, "wsprnet", False))
        tport = int(getattr(args, "telnet_port", 0) or 0)
        thost = str(getattr(args, "telnet_host", "0.0.0.0") or "0.0.0.0")
        self.telnet = TelnetSkimmerServer(thost, tport, spotter_call=args.call or "HIRAM") if tport > 0 else None
        self.recent_mcu_seen: set[str] = set()

    def set_identity(self, call: str = "", grid: str = "") -> None:
        if call:
            c = call.strip().upper()[:16]
            self.pskr.call = c
            self.wsprnet.call = c
            if self.telnet is not None:
                self.telnet.spotter_call = c
        if grid:
            g = grid.strip().upper()[:6]
            self.pskr.grid = g
            self.wsprnet.grid = g
            if self.telnet is not None:
                self.telnet.grid = g

    def configure(self, pskr_enabled: bool | None = None, wsprnet_enabled: bool | None = None, call: str = "", grid: str = "") -> None:
        self.set_identity(call=call, grid=grid)
        if pskr_enabled is not None:
            self.pskr.enabled = bool(pskr_enabled)
        if wsprnet_enabled is not None:
            self.wsprnet.enabled = bool(wsprnet_enabled)

    def submit_spot(self, sp: dict[str, Any]) -> dict[str, bool]:
        mode = str(sp.get("mode") or "FT8").strip().upper()
        pskr_ok = self.pskr.enqueue(sp)
        wspr_ok = self.wsprnet.submit(sp) if mode == "WSPR" else False
        tel_ok = self.telnet.publish_threadsafe(sp) if self.telnet is not None else False
        return {"pskr": pskr_ok, "wsprnet": wspr_ok, "telnet": tel_ok}

    def ingest_mcu_state(self, state: dict[str, Any]) -> None:
        """Auto-extract spots from MCU ft8_rows and wspr_rows so spotting works even headless."""
        if self.telnet is not None and int(state.get("freq_hz") or 0) >= 100_000:
            self.telnet.current_freq_hz = int(state["freq_hz"])
        if not (self.pskr.enabled or self.wsprnet.enabled or self.telnet is not None):
            return
        dial_hz = int(state.get("freq_hz") or 0)
        if dial_hz < 100_000:
            return
        mode_str = str(state.get("mode") or "").upper()
        for r in state.get("ft8_rows") or []:
            text = str(r.get("text") or "").strip().upper()
            hz = int(r.get("hz") or 0)
            snr = int(r.get("snr") or 0)
            sig = f"F:{dial_hz}:{hz}:{text}"
            if not text or sig in self.recent_mcu_seen:
                continue
            self.recent_mcu_seen.add(sig)
            if len(self.recent_mcu_seen) > 400:
                self.recent_mcu_seen.clear()
            parts = text.split()
            call = ""
            grid = ""
            if len(parts) >= 2 and parts[0] == "CQ":
                idx = 2 if (len(parts) >= 3 and len(parts[1]) <= 4 and parts[1].isalpha()) else 1
                if idx < len(parts):
                    call = parts[idx]
                if idx + 1 < len(parts) and self.GRID_RE.fullmatch(parts[idx + 1]):
                    grid = parts[idx + 1]
            elif len(parts) >= 2:
                call = parts[1]
                if len(parts) >= 3 and self.GRID_RE.fullmatch(parts[2]):
                    grid = parts[2]
            if call and not call.startswith("<") and self.CALL_RE.fullmatch(call):
                m_name = "JS8" if "JS8" in mode_str else "FT8"
                self.submit_spot({
                    "call": call,
                    "grid": grid,
                    "freq_hz": dial_hz + hz,
                    "dial_hz": dial_hz,
                    "snr": snr,
                    "mode": m_name,
                    "ts": int(time.time()),
                })
        for r in state.get("wspr_rows") or []:
            call = str(r.get("call") or "").strip().upper()
            grid = str(r.get("grid") or "").strip().upper()
            hz = int(r.get("hz") or 1500)
            snr = int(r.get("snr") or -20)
            dbm = int(r.get("dbm") or 37)
            sig = f"W:{dial_hz}:{hz}:{call}:{grid}:{int(time.time()) // 120}"
            if not call or sig in self.recent_mcu_seen:
                continue
            self.recent_mcu_seen.add(sig)
            self.submit_spot({
                "call": call,
                "grid": grid,
                "freq_hz": dial_hz + hz,
                "dial_hz": dial_hz,
                "snr": snr,
                "dbm": dbm,
                "mode": "WSPR",
                "ts": int(time.time()),
            })

    def status_dict(self) -> dict[str, Any]:
        with self.pskr.lock:
            pskr_q = len(self.pskr.queue)
            pskr_sent = self.pskr.sent_count
            pskr_ts = self.pskr.last_sent_ts
            pskr_err = self.pskr.last_err
        with self.wsprnet.lock:
            wn_sent = self.wsprnet.sent_count
            wn_err = self.wsprnet.last_err
        return {
            "call": self.pskr.call,
            "grid": self.pskr.grid,
            "pskr_enabled": self.pskr.enabled,
            "pskr_sent": pskr_sent,
            "pskr_queued": pskr_q,
            "pskr_last_ts": pskr_ts,
            "pskr_err": pskr_err,
            "wsprnet_enabled": self.wsprnet.enabled,
            "wsprnet_sent": wn_sent,
            "wsprnet_err": wn_err,
            "telnet_port": self.telnet.port if self.telnet is not None else 0,
            "telnet_clients": len(self.telnet.clients) if self.telnet is not None else 0,
            "telnet_spots": self.telnet.spots_emitted if self.telnet is not None else 0,
        }


class TciRxRelay:
    """LAN TCI 1.9 WebSocket RX client for optional Hiram Phased Array antenna bridging.

    Runs inside hiram_remote.py's asyncio loop so https://hiramfirmware.org clients can
    use a LAN ws://hiram-array.local:50001 Hub without mixed-content blocks, even remotely.
    """

    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.standby: bool = False  # Keep LAN TCI pre-connected & VFO-synced for instant A/B switch
        self.active: bool = False   # True = mux TCI audio/waterfall to browser; False = radio audio/waterfall
        self.url: str = ""
        self.connected: bool = False
        self.error: str = ""
        self.mode: str = "auto_null"
        self.az: float = 0.0
        self.el: float = 15.0
        self.null_az: float = 155.0
        self.null_el: float = 0.0
        self.manual_phase: float = 0.0
        self.manual_gain: float = 0.0
        self.center_hz: int = 1200
        self.freq_hz: int = 0
        self.rate_hz: int = 500
        self.smeter_dbm: float = -120.0
        self.floor_delta_db: float = 0.0
        self.nodes: int = 0
        self.node_list: list[dict[str, Any]] = []
        self.cal_active: bool = False
        self.cal_locked: bool = False
        self.ref_locked: bool = False
        self.ref_snr_db: float = 0.0
        self.health: str = "uncal"
        self.flea_on: bool = False
        self.trx: bool = False
        self._pending_cmds: deque[str] = deque(maxlen=64)
        self._reconnect_req: bool = False
        self._wake_evt: asyncio.Event | None = None
        self._loop: asyncio.AbstractEventLoop | None = None
        self._pcm_q: deque[list[int]] = deque(maxlen=128)
        self._last_sent_freq: int = 0
        self._last_sent_trx: bool | None = None

    def configure(self, msg: dict[str, Any]) -> dict[str, Any]:
        with self.lock:
            if "url" in msg and msg["url"] is not None:
                u = str(msg["url"]).strip()
                if u and not (u.startswith("ws://") or u.startswith("wss://")):
                    return {"type": "ack", "ok": False, "cmd": "tci_rx_set", "error": "TCI URL must start with ws:// or wss://"}
                if u != self.url:
                    self.url = u
                    self._reconnect_req = True
            if "standby" in msg:
                want_sb = bool(msg["standby"])
                if want_sb != self.standby:
                    self.standby = want_sb
                    self._reconnect_req = True
                    if not want_sb:
                        self.active = False
                        self.connected = False
                        self.error = ""
                        self._pcm_q.clear()
            if "active" in msg:
                want = bool(msg["active"])
                if want and not self.url:
                    return {"type": "ack", "ok": False, "cmd": "tci_rx_set", "error": "Configure a TCI URL in Hub Settings first."}
                if want and not self.standby:
                    self.standby = True
                    self._reconnect_req = True
                if want != self.active:
                    self.active = want
                    # Keep warm connection alive when toggling active <-> standby for instant A/B switching!
                    if not want and not self.standby:
                        self._reconnect_req = True
                        self.connected = False
                        self.error = ""
                        self._pcm_q.clear()
            if "mode" in msg and msg["mode"]:
                m = str(msg["mode"]).strip().lower()
                if m in ("auto_null", "steer_null", "mrc_cursor", "mrc_az", "manual", "radio_a", "radio_b"):
                    self.mode = m
                    self._pending_cmds.append(f"hiram_mode:{m};")
            if "az" in msg and msg["az"] is not None:
                self.az = float(msg["az"]) % 360.0
                if "el" in msg and msg["el"] is not None:
                    self.el = max(0.0, min(90.0, float(msg["el"])))
                self._pending_cmds.append(f"hiram_steer:{self.az:.1f},{self.el:.1f};")
            elif "el" in msg and msg["el"] is not None:
                self.el = max(0.0, min(90.0, float(msg["el"])))
                self._pending_cmds.append(f"hiram_steer:{self.az:.1f},{self.el:.1f};")
            if "null_az" in msg and msg["null_az"] is not None:
                self.null_az = float(msg["null_az"]) % 360.0
                if "null_el" in msg and msg["null_el"] is not None:
                    self.null_el = max(0.0, min(90.0, float(msg["null_el"])))
                self._pending_cmds.append(f"hiram_null:{self.null_az:.1f},{self.null_el:.1f};")
            if "manual_phase" in msg or "manual_gain" in msg:
                if "manual_phase" in msg and msg["manual_phase"] is not None:
                    self.manual_phase = max(-180.0, min(180.0, float(msg["manual_phase"])))
                if "manual_gain" in msg and msg["manual_gain"] is not None:
                    self.manual_gain = max(-24.0, min(24.0, float(msg["manual_gain"])))
                self.mode = "manual"
                self._pending_cmds.append(f"hiram_manual:{self.manual_phase:.1f},{self.manual_gain:.1f};")
            if "center_hz" in msg and msg["center_hz"] is not None:
                c = max(300, min(2500, int(msg["center_hz"])))
                self.center_hz = c
                self._pending_cmds.append(f"hiram_center:{c};")
            if "freq_hz" in msg and msg["freq_hz"]:
                hz = int(msg["freq_hz"])
                if 100_000 <= hz <= 500_000_000:
                    self.freq_hz = hz
                    self._last_sent_freq = hz
                    self._pending_cmds.append(f"vfo:0,0,{hz};")
            if "cal" in msg and msg["cal"]:
                c = str(msg["cal"]).strip().lower()
                if c in ("start", "stop", "clear"):
                    self._pending_cmds.append(f"hiram_cal:{c};")
            if "trx" in msg:
                t = bool(msg["trx"])
                self.trx = t
                self._last_sent_trx = t
                self._pending_cmds.append(f"trx:0,{'true' if t else 'false'};")
            st = self._status_locked()
        self._notify()
        return {"type": "ack", "ok": True, "cmd": "tci_rx_set", "tci_rx": st}

    def _notify(self) -> None:
        loop = self._loop
        evt = self._wake_evt
        if loop is not None and evt is not None:
            try:
                loop.call_soon_threadsafe(evt.set)
            except Exception:
                pass

    def sync_radio_state(self, freq_hz: int, tx_now: bool) -> None:
        changed = False
        with self.lock:
            if not (self.standby or self.active):
                return
            if freq_hz >= 100_000 and freq_hz != self._last_sent_freq:
                self.freq_hz = freq_hz
                self._last_sent_freq = freq_hz
                self._pending_cmds.append(f"vfo:0,0,{freq_hz};")
                changed = True
            if self._last_sent_trx is None or tx_now != self._last_sent_trx:
                self.trx = tx_now
                self._last_sent_trx = tx_now
                self._pending_cmds.append(f"trx:0,{'true' if tx_now else 'false'};")
                changed = True
        if changed:
            self._notify()

    def _status_locked(self) -> dict[str, Any]:
        return {
            "standby": self.standby,
            "active": self.active,
            "connected": self.connected,
            "url": self.url,
            "error": self.error,
            "mode": self.mode,
            "az": round(self.az, 1),
            "el": round(self.el, 1),
            "null_az": round(self.null_az, 1),
            "null_el": round(self.null_el, 1),
            "manual_phase": round(self.manual_phase, 1),
            "manual_gain": round(self.manual_gain, 1),
            "center_hz": self.center_hz,
            "rate_hz": self.rate_hz,
            "smeter_dbm": round(self.smeter_dbm, 1),
            "floor_delta_db": round(self.floor_delta_db, 1),
            "nodes": self.nodes,
            "node_list": list(self.node_list),
            "cal_active": self.cal_active,
            "cal_locked": self.cal_locked,
            "ref_locked": self.ref_locked,
            "ref_snr_db": round(self.ref_snr_db, 1),
            "health": self.health,
            "flea_on": self.flea_on,
            "via": "bridge",
        }

    def status_dict(self) -> dict[str, Any]:
        with self.lock:
            return self._status_locked()

    def pop_pcm_samples(self) -> list[int]:
        out: list[int] = []
        with self.lock:
            while self._pcm_q:
                out.extend(self._pcm_q.popleft())
        return out

    def _handle_text(self, text: str) -> None:
        for raw in text.split(";"):
            cmd = raw.strip()
            if not cmd:
                continue
            name, _, rest = cmd.partition(":")
            name = name.strip().lower()
            parts = [p.strip() for p in rest.split(",")] if rest else []
            with self.lock:
                if name == "iq_samplerate" and parts:
                    try:
                        self.rate_hz = int(float(parts[0]))
                    except ValueError:
                        pass
                elif name == "rx_smeter" and len(parts) >= 3:
                    try:
                        self.smeter_dbm = float(parts[2])
                    except ValueError:
                        pass
                elif name == "hiram_mode" and parts:
                    self.mode = parts[0].lower()
                elif name == "hiram_steer" and parts:
                    try:
                        self.az = float(parts[0]) % 360.0
                        if len(parts) >= 2:
                            self.el = float(parts[1])
                    except ValueError:
                        pass
                elif name == "hiram_null" and parts:
                    try:
                        self.null_az = float(parts[0]) % 360.0
                        if len(parts) >= 2:
                            self.null_el = float(parts[1])
                    except ValueError:
                        pass
                elif name == "hiram_manual" and len(parts) >= 2:
                    try:
                        self.manual_phase = float(parts[0])
                        self.manual_gain = float(parts[1])
                    except ValueError:
                        pass
                elif name == "hiram_center" and parts:
                    try:
                        self.center_hz = max(300, min(2500, int(float(parts[0]))))
                    except ValueError:
                        pass
                elif name == "hiram_nodes":
                    nl: list[dict[str, Any]] = []
                    for entry in parts:
                        cols = entry.split("|")
                        if len(cols) >= 6:
                            try:
                                pkts_s = cols[3].split("=", 1)[-1]
                                drops_s = cols[4].split("=", 1)[-1]
                                batt_s = cols[5].split("=", 1)[-1]
                                nl.append({
                                    "slot": cols[0],
                                    "uid": cols[1],
                                    "pkts": int(pkts_s),
                                    "drops": int(drops_s),
                                    "batt": int(batt_s),
                                    "ok": cols[1] != "SIM" and int(pkts_s) >= 0,
                                })
                            except ValueError:
                                pass
                    self.node_list = nl
                elif name == "hiram_status":
                    for item in parts:
                        k, _, v = item.partition("=")
                        k = k.strip().lower()
                        v = v.strip()
                        try:
                            if k == "mode" and v:
                                self.mode = v.lower()
                            elif k == "center_hz":
                                self.center_hz = max(300, min(2500, int(float(v))))
                            elif k == "az":
                                self.az = float(v) % 360.0
                            elif k == "el":
                                self.el = float(v)
                            elif k == "null_az":
                                self.null_az = float(v) % 360.0
                            elif k == "null_el":
                                self.null_el = float(v)
                            elif k == "manual_phase":
                                self.manual_phase = float(v)
                            elif k == "manual_gain":
                                self.manual_gain = float(v)
                            elif k == "floor_delta_db":
                                self.floor_delta_db = float(v)
                            elif k == "nodes":
                                self.nodes = int(v)
                            elif k == "cal_active":
                                self.cal_active = v.lower() == "true"
                            elif k == "cal_locked":
                                self.cal_locked = v.lower() == "true"
                            elif k == "ref_locked":
                                self.ref_locked = v.lower() == "true"
                            elif k == "ref_snr_db":
                                self.ref_snr_db = float(v)
                            elif k == "health" and v:
                                self.health = v.lower()
                            elif k == "flea_on":
                                self.flea_on = v.lower() == "true"
                        except ValueError:
                            pass
                elif name == "hiram_cal" and parts:
                    self.cal_active = parts[0].lower() == "active"

    def _handle_binary(self, data: bytes) -> None:
        if len(data) < 68:
            return
        hdr = struct.unpack_from("<16I", data, 0)
        srate = hdr[1] or 48000
        fmt = hdr[2]
        n_floats = hdr[5]
        stype = hdr[6]
        chans = max(1, hdr[7])
        # TCI RX audio stream: stype == 1, fmt == 3 (float32)
        if stype != 1 or fmt != 3 or n_floats <= 0:
            return
        avail_floats = (len(data) - 64) // 4
        n_use = min(n_floats, avail_floats)
        n_frames = n_use // chans
        if n_frames <= 0:
            return
        floats = struct.unpack_from(f"<{n_use}f", data, 64)
        decim = max(1, int(round(srate / 12000.0)))
        out: list[int] = []
        inv = 24000.0 / float(decim)
        for i in range(0, n_frames - decim + 1, decim):
            acc = 0.0
            for j in range(decim):
                acc += floats[(i + j) * chans]
            s = int(acc * inv)
            if s > 32767:
                s = 32767
            elif s < -32768:
                s = -32768
            out.append(s)
        if out:
            with self.lock:
                # Keep warm TCI PCM ring continuously fed while connected so switching to Array is instantaneous
                if (self.standby or self.active) and not self.trx:
                    self._pcm_q.append(out)

    async def run_loop(self, stop_evt: asyncio.Event) -> None:
        self._loop = asyncio.get_running_loop()
        self._wake_evt = asyncio.Event()
        ws: SimpleWsClient | None = None
        recv_task: asyncio.Task[Any] | None = None
        while not stop_evt.is_set():
            with self.lock:
                want_conn = self.standby or self.active
                url = self.url
                reconn = self._reconnect_req
                self._reconnect_req = False
            if not want_conn or not url:
                if recv_task is not None:
                    recv_task.cancel()
                    recv_task = None
                if ws is not None:
                    try:
                        await ws.close()
                    except Exception:
                        pass
                    ws = None
                with self.lock:
                    self.connected = False
                self._wake_evt.clear()
                try:
                    await asyncio.wait_for(self._wake_evt.wait(), timeout=0.5)
                except asyncio.TimeoutError:
                    pass
                continue
            if reconn and ws is not None:
                if recv_task is not None:
                    recv_task.cancel()
                    recv_task = None
                try:
                    await ws.close()
                except Exception:
                    pass
                ws = None
            if ws is None:
                try:
                    # Resolve IPv4 explicitly first so macOS mDNS (.local) doesn't stall waiting on IPv6 AAAA
                    conn_url = url
                    p_u = urllib.parse.urlparse(url)
                    if p_u.hostname and p_u.hostname.endswith(".local"):
                        infos = await asyncio.to_thread(
                            socket.getaddrinfo, p_u.hostname, p_u.port or 50001, socket.AF_INET, socket.SOCK_STREAM
                        )
                        if infos:
                            ip4 = infos[0][4][0]
                            netloc = f"{ip4}:{p_u.port}" if p_u.port else ip4
                            conn_url = p_u._replace(netloc=netloc).geturl()
                    ws = await asyncio.wait_for(SimpleWsClient.connect(conn_url), timeout=4.5)
                    with self.lock:
                        self.connected = True
                        self.error = ""
                        init_cmds = ["start;", "audio_start:0;", f"hiram_mode:{self.mode};", f"hiram_steer:{self.az:.1f},{self.el:.1f};"]
                        if self.freq_hz >= 100_000:
                            init_cmds.append(f"vfo:0,0,{self.freq_hz};")
                        if self.trx:
                            init_cmds.append("trx:0,true;")
                    for c in init_cmds:
                        await ws.send_text(c)
                    recv_task = asyncio.create_task(ws.recv())
                    print(f"[{time.strftime('%H:%M:%S')}] [tci-rx] Connected to Hiram Array Hub at {url} ({conn_url})")
                    sys.stdout.flush()
                except Exception as exc:
                    err_txt = (str(exc) or type(exc).__name__)[:120]
                    with self.lock:
                        self.connected = False
                        self.error = err_txt
                    print(f"[{time.strftime('%H:%M:%S')}] [tci-rx] Connect failed ({url}): {err_txt}", file=sys.stderr)
                    sys.stdout.flush()
                    await asyncio.sleep(2.5)
                    continue

            # Drain any queued outbound TCI commands without ever cancelling the in-flight recv_task
            to_send: list[str] = []
            with self.lock:
                while self._pending_cmds:
                    to_send.append(self._pending_cmds.popleft())
            try:
                for c in to_send:
                    await ws.send_text(c)
                self._wake_evt.clear()
                wake_task = asyncio.create_task(self._wake_evt.wait())
                stop_task = asyncio.create_task(stop_evt.wait())
                done, _ = await asyncio.wait(
                    {recv_task, wake_task, stop_task},
                    return_when=asyncio.FIRST_COMPLETED,
                )
                for aux in (wake_task, stop_task):
                    if not aux.done():
                        aux.cancel()
                if recv_task in done:
                    msg = recv_task.result()
                    if msg is None:
                        raise RuntimeError("TCI WebSocket closed")
                    if isinstance(msg, bytes):
                        self._handle_binary(msg)
                    elif isinstance(msg, str):
                        self._handle_text(msg)
                    recv_task = asyncio.create_task(ws.recv())
            except Exception as exc:
                err_txt = (str(exc) or type(exc).__name__)[:120]
                if recv_task is not None and not recv_task.done():
                    recv_task.cancel()
                recv_task = None
                with self.lock:
                    self.connected = False
                    self.error = err_txt
                print(f"[{time.strftime('%H:%M:%S')}] [tci-rx] Disconnected ({err_txt}); reconnecting...", file=sys.stderr)
                sys.stdout.flush()
                try:
                    await ws.close()
                except Exception:
                    pass
                ws = None
                await asyncio.sleep(1.5)
        if recv_task is not None:
            recv_task.cancel()
        if ws is not None:
            try:
                await ws.close()
            except Exception:
                pass


class RadioBackend:
    """Thread-safe wrapper around Ferrite Link (`tools/ferrite_link.py`) or offline `--demo` mode."""

    def __init__(self, args: argparse.Namespace) -> None:
        self.args = args
        self.demo = bool(args.demo)
        self.rx_only = bool(args.rx_only)
        self.flea_only = bool(args.flea_only) and not self.rx_only
        self.allow_tx = (not self.rx_only) and (not self.flea_only)
        self.station_name = args.name or ("Demo RT-950 Pro" if self.demo else "RT-950 Pro")
        self.radio: Any = None
        self.link: Any = None
        self.fl: Any = None
        self.io_lock = threading.Lock()
        self.port_desc = "DEMO" if self.demo else args.port
        self.audio_enabled = False
        self.poll_ok_seq = 0
        self.audio_stream_active = False
        self.audio_mode = 0  # 0=off, 1=8-bit µ-law (38 dB), 2=12-bit linear PCM (72 dB)
        self.audio_renew_at = 0.0
        self._usb_reopen_at = 0.0
        self.wf_frames_sent = 0
        self.radio_call = args.call or ""
        self.session_id = ""
        self.base_url = args.url.rstrip("/")
        self.last_mode = ""
        self.cw_power_cached: int | None = 1
        self.cw_step_hz: int | None = None
        self.cw_shift_hz: int = 0
        self.cw_agc: int = 0
        self.cw_nr: int = 0
        self.cw_atten_idx: int = 0
        self.ssb_atten_idx: int = 0
        self.ui_timeouts: int = 0
        self.voice_tx_active: bool = False
        self.voice_tx_accepting: bool = False
        self.voice_tx_lock = threading.Lock()
        self.voice_tx_queue = bytearray()
        self.voice_tx_ring_used: int = 0
        self.voice_tx_start_ts: float = 0.0
        self.voice_tx_bytes_sent: int = 0
        self.voice_tx_last_ts: float = 0.0
        self.last_state: dict[str, Any] | None = None
        self.last_screen_id: str = ""
        self.in_transition: bool = False
        self.transition_until: float = 0.0
        self.auto_usb_clock: bool = True
        self.last_usb_clock_sync: float = 0.0
        self.last_usb_clock_utc: int = 0
        self.cal_cache: dict[str, Any] = {}
        self.aprs_cache: dict[str, Any] | None = None
        self.aprs_cache_at: float = 0.0
        self.aprs_watch: bool = False
        self._demo_aprs: dict[str, Any] = _make_demo_aprs()
        self.cal_cache_at: float = 0.0
        self.pcm_accum: list[int] = []
        self._rx_raw_q: deque[bytes] = deque(maxlen=512)
        self._rx_ulaw_q: deque[bytes] = deque(maxlen=512)
        self.wf_marker: int = 1
        self.demo_mode = "SSB"
        self.demo_freq_hz = 28_400_000
        self.demo_t0 = time.monotonic()
        self.demo_wspr_drift = 0
        self.spots = SpotHub(args)
        self.tci_rx = TciRxRelay()
        self.tci_server: Any = None
        self.tci_audio_clients_active: bool = False
        self._tci_pcm_q: deque[list[int]] = deque(maxlen=64)
        self.last_saved_count: int = -1
        self.last_ft8_peer: str = ""
        self.wspr_tx_slot: int = -1
        self.last_wspr_slot: int = -1
        self.scatter_burst_until: float = 0.0
        self.last_rx_audio_ts: float = 0.0
        self.call_grid_seen: dict[str, str] = {}
        self.call_snr_seen: dict[str, tuple[int | None, int | None]] = {}
        self.session_auto_qsos: list[dict[str, Any]] = []
        self.seen_auto_qso_keys: set[str] = set()

    def connect(self) -> None:
        if self.demo:
            return
        import ferrite_link as fl  # noqa: PLC0415

        self.fl = fl
        resolved = fl.resolve_port(None if self.args.port == "auto" else self.args.port)
        self.port_desc = resolved
        self.radio = fl.Radio(resolved, pin=self.args.radio_pin, name=b"hiram_remote")
        self.link = self.radio.link
        # Tap every Link.answers() call so live USB audio/waterfall packets flow immediately into lock-free
        # deques even while poll_state() holds io_lock during a multi-chunk UI readback (zero 1 s bursts!).
        orig_answers = self.link.answers

        def _tapped_answers(*a: Any, **kw: Any) -> Any:
            res = orig_answers(*a, **kw)
            if self.link.raw:
                self._rx_raw_q.extend(self.link.raw)
                self.link.raw.clear()
            if self.link.audio:
                self._rx_ulaw_q.extend(self.link.audio)
                self.link.audio.clear()
            return res

        self.link.answers = _tapped_answers
        if not self.radio_call:
            try:
                info = fl.read_info(self.link)
                if info.get("callsign"):
                    self.radio_call = str(info["callsign"])
            except Exception:
                pass
        if self.radio_call and not self.spots.pskr.call:
            self.spots.set_identity(call=self.radio_call)
        if (self.args.audio or getattr(self.args, "tci_port", 0) or getattr(self.args, "tci_only", False)) and getattr(self.link.p, "ser", None) is not None:
            self._start_audio_stream_locked()
        # Immediately discipline radio UTC via USB host NTP (`CLOCK 0x63`, sub-20 ms aligned to integer second)
        # so FT8, JS8Call, WSPR, Scatter, RAD950, and Satellites work indoors without waiting for GPS lock.
        try:
            with self.io_lock:
                res = self.sync_clock_usb_locked(align_second=True)
            ts = time.strftime("%Y-%m-%d %H:%M:%SZ", time.gmtime(res["utc"]))
            print(f"[clock] Synced radio UTC via USB host NTP ({ts}, edge offset {res['edge_ms']:+d} ms).")
            sys.stdout.flush()
        except Exception as exc:
            print(f"[clock] Initial USB UTC sync skipped ({exc}).", file=sys.stderr)

    def _start_audio_stream_locked(self) -> bool:
        """Promote UART_CPS to 230400 baud and enable 12-bit PCM (fallback u-law) RX audio stream."""
        if self.demo or self.link is None or self.fl is None or getattr(self.link.p, "ser", None) is None:
            return False
        if self.audio_stream_active:
            return True
        fl = self.fl
        try:
            self.link.ok(fl.BAUD, struct.pack("<I", 230_400))
            time.sleep(0.05)
            self.link.p.baud(230_400)
            self.link.hello(b"hiram_remote")
            try:
                self.link.ok(fl.AUDIO, b"\x02")
                self.audio_mode = 2
                print("[audio] USB 230400 12-bit linear PCM (72 dB DR) + 384-bin waterfall stream enabled.")
            except Exception:
                self.link.ok(fl.AUDIO, b"\x01")
                self.audio_mode = 1
                print("[audio] USB 230400 8-bit µ-law (38 dB DR; flash updated firmware for 12-bit 72 dB PCM) + waterfall enabled.")
            self.audio_stream_active = True
            self.audio_renew_at = time.monotonic()
            sys.stdout.flush()
            return True
        except Exception as exc:
            print(f"[audio] Could not start 230400 USB audio stream ({exc}); continuing without live audio.", file=sys.stderr)
            return False

    def ensure_audio_stream(self) -> bool:
        if self.demo or self.audio_stream_active:
            return True
        with self.io_lock:
            return self._start_audio_stream_locked()

    def pop_tci_pcm_chunks(self) -> list[list[int]]:
        chunks: list[list[int]] = []
        while self._tci_pcm_q:
            chunks.append(self._tci_pcm_q.popleft())
        return chunks

    def sync_clock_usb_locked(self, align_second: bool = True) -> dict[str, Any]:
        """Send Ferrite Link `CLOCK 0x63` aligned to the exact integer UTC second boundary."""
        if self.demo or self.link is None or self.fl is None:
            now_u = int(time.time())
            self.last_usb_clock_sync = time.monotonic()
            self.last_usb_clock_utc = now_u
            return {"utc": now_u, "edge_ms": 0}
        if align_second:
            now_f = time.time()
            rem = 1.0 - (now_f % 1.0)
            if 0.008 < rem < 0.995:
                time.sleep(max(0.0, rem - 0.004))
                while (time.time() % 1.0) > 0.5:
                    time.sleep(0.0005)
        t_send = time.time()
        utc_sec = int(round(t_send))
        edge_ms = int(round((t_send - utc_sec) * 1000.0))
        self.link.ok(self.fl.CLOCK, struct.pack("<I", utc_sec))
        self.last_usb_clock_sync = time.monotonic()
        self.last_usb_clock_utc = utc_sec
        return {"utc": utc_sec, "edge_ms": edge_ms}

    def close(self) -> None:
        if self.radio is not None:
            with self.io_lock:
                if self.audio_stream_active and self.fl is not None:
                    try:
                        self.link.ok(self.fl.AUDIO, b"\x00")
                        if getattr(self.link.p, "ser", None) is not None:
                            self.link.ok(self.fl.BAUD, struct.pack("<I", 115_200))
                            time.sleep(0.05)
                            self.link.p.baud(115_200)
                    except Exception:
                        pass
                try:
                    self.radio.close()
                except Exception:
                    pass
            self.radio = None
            self.link = None

    def _read_sat_info_locked(self) -> dict[str, Any]:
        WHAT_SAT, WHAT_SAT_INFO, SAT_NO_DECL = 12, 13, 0x7FFF
        count = 0
        decl_deg = None
        stamp_utc = 0
        written_utc = 0
        try:
            first = 0
            while first < 32:
                st, r = self.link.ask(self.fl.READ_MANY, struct.pack("<BHH", WHAT_SAT, first, 32 - first))
                if st != 0 or len(r) < 2:
                    break
                nxt = struct.unpack_from("<H", r, 0)[0]
                off = 2
                while off + 3 <= len(r):
                    rec_len = r[off + 2]
                    off += 3 + rec_len
                    count += 1
                if nxt <= first or nxt >= 32:
                    break
                first = nxt
        except Exception:
            pass
        try:
            st, r = self.link.ask(self.fl.READ_MANY, struct.pack("<BHH", WHAT_SAT_INFO, 0, 1))
            if st == 0 and len(r) >= 21 and r[4] == 16:
                decl_i16 = struct.unpack_from("<h", r, 5)[0]
                if decl_i16 != SAT_NO_DECL:
                    decl_deg = round(decl_i16 / 10.0, 1)
                stamp_utc, written_utc = struct.unpack_from("<II", r, 9)
        except Exception:
            pass
        now_u = int(time.time())
        ref_u = written_utc or stamp_utc
        age_h = round(max(0.0, (now_u - ref_u) / 3600.0), 1) if ref_u > 1_600_000_000 else None
        return {"count": count, "decl_deg": decl_deg, "stamp_utc": stamp_utc, "written_utc": written_utc, "age_h": age_h}

    def poll_aprs_snapshot_locked(self) -> dict[str, Any]:
        """Read full APRS state (SETTINGS aprs_mode/tracker, WHAT_APRS 138 B cfg, HEARD 0x52, MSGS 0x53)."""
        if self.demo or self.link is None or self.fl is None:
            self._demo_aprs["unread"] = sum(1 for m in self._demo_aprs["msgs"] if m.get("in") and m.get("state") == "unread")
            self._demo_aprs["updated_at"] = int(time.time())
            self.aprs_cache = self._demo_aprs
            self.aprs_cache_at = time.monotonic()
            return self._demo_aprs

        s_rec = bytes(self.link.read(self.fl.SETTINGS, 0))
        region = int(s_rec[SETTINGS_REGION_OFFSET]) if len(s_rec) > SETTINGS_REGION_OFFSET else 0
        aprs_mode = bool(s_rec[SETTINGS_APRS_MODE_OFFSET]) if len(s_rec) > SETTINGS_APRS_MODE_OFFSET else False
        aprs_fixed = bool(s_rec[SETTINGS_FLAGS_OFFSET] & SETTINGS_APRS_FIXED_MASK) if len(s_rec) > SETTINGS_FLAGS_OFFSET else False
        aprs_mute = bool(s_rec[SETTINGS_APRS_MUTE_OFFSET]) if len(s_rec) > SETTINGS_APRS_MUTE_OFFSET else True
        tracker = bool(s_rec[SETTINGS_TRACKER_OFFSET]) if len(s_rec) > SETTINGS_TRACKER_OFFSET else False
        reg_mhz = APRS_REGION_FREQ_MHZ.get(region, 144.390)

        a_rec = bytes(self.link.read(self.fl.APRS, 0))
        cfg = _decode_aprs_cfg(a_rec)
        eff_mhz = cfg.get("freq_mhz") or reg_mhz

        heard: list[dict[str, Any]] = []
        idx, total_h = 0, None
        while total_h is None or idx < total_h:
            r = self.link.ok(self.fl.HEARD, bytes([idx & 0xFF, 0, 0, 1]))
            if not r:
                break
            total_h = r[0]
            off = 1
            if off >= len(r):
                break
            prev = idx
            while off < len(r):
                st, off = _parse_aprs_station(r, off)
                heard.append(st)
                idx += 1
            if idx == prev:
                break

        msgs: list[dict[str, Any]] = []
        mi, total_m = 0, None
        while total_m is None or mi < total_m:
            r = self.link.ok(self.fl.MSGS, struct.pack("<H", mi))
            if len(r) < 2:
                break
            total_m = struct.unpack_from("<H", r, 0)[0]
            off = 2
            if off >= len(r):
                break
            prev = mi
            while off < len(r):
                m_item, off = _parse_aprs_message(r, off)
                msgs.append(m_item)
                mi += 1
            if mi == prev:
                break

        snap = {
            "supported": True,
            "aprs_mode": aprs_mode,
            "tracker": tracker,
            "aprs_mute": aprs_mute,
            "aprs_fixed": aprs_fixed,
            "region": region,
            "region_freq_mhz": reg_mhz,
            "effective_freq_mhz": round(float(eff_mhz), 4),
            "unread": sum(1 for m in msgs if m["in"] and m["state"] == "unread"),
            "cfg": cfg,
            "heard": heard,
            "msgs": msgs,
            "updated_at": int(time.time()),
        }
        self.aprs_cache = snap
        self.aprs_cache_at = time.monotonic()
        return snap

    def _recover_usb_baud_locked(self) -> bool:
        """Self-heal after LINK-11.1 drops UART_CPS back to 115200 on a framing glitch."""
        if self.demo or self.link is None or self.fl is None or getattr(self.link.p, "ser", None) is None:
            return False
        fl = self.fl
        try:
            self.link.p.baud(115_200)
            time.sleep(0.05)
            self.link.hello(b"hiram_remote")
            if self.args.audio or getattr(self.args, "tci_port", 0) or getattr(self.args, "tci_only", False) or self.audio_stream_active:
                self.link.ok(fl.BAUD, struct.pack("<I", 230_400))
                time.sleep(0.05)
                self.link.p.baud(230_400)
                self.link.hello(b"hiram_remote")
                try:
                    self.link.ok(fl.AUDIO, b"\x02")
                    self.audio_mode = 2
                except Exception:
                    self.link.ok(fl.AUDIO, b"\x01")
                    self.audio_mode = 1
                self.audio_stream_active = True
                self.audio_renew_at = time.monotonic()
            print(f"[{time.strftime('%H:%M:%S')}] [usb] Auto-recovered serial baud link after LINK-11.1 fallback.")
            sys.stdout.flush()
            return True
        except Exception as exc:
            print(f"[{time.strftime('%H:%M:%S')}] [usb] Baud recovery attempt failed ({exc}).", file=sys.stderr)
            return False

    @staticmethod
    def _is_serial_disconnect(exc: BaseException) -> bool:
        if isinstance(exc, OSError):
            return True
        s = str(exc).lower()
        return any(
            tok in s
            for tok in (
                "device not configured",
                "errno 6",
                "errno 5",
                "input/output error",
                "bad file descriptor",
                "port is not open",
                "write failed",
                "clearcommerror",
                "serialexception",
                "no such file or directory",
            )
        )

    def _reopen_usb_port_locked(self) -> bool:
        """Close a stale serial FD and reopen the radio USB port while preserving the same Web Remote session URL."""
        if self.demo or self.fl is None:
            return False
        now_m = time.monotonic()
        if (now_m - self._usb_reopen_at) < 2.0:
            return False
        self._usb_reopen_at = now_m
        fl = self.fl
        if self.radio is not None:
            try:
                self.radio.close()
            except Exception:
                pass
            self.radio = None
            self.link = None
            self.audio_stream_active = False
        try:
            target = None if self.args.port == "auto" else self.args.port
            resolved = fl.resolve_port(target)
            self.port_desc = resolved
            self.radio = fl.Radio(resolved, pin=self.args.radio_pin, name=b"hiram_remote")
            self.link = self.radio.link
            orig_answers = self.link.answers

            def _tapped_answers(*a: Any, **kw: Any) -> Any:
                res = orig_answers(*a, **kw)
                if self.link.raw:
                    self._rx_raw_q.extend(self.link.raw)
                    self.link.raw.clear()
                if self.link.audio:
                    self._rx_ulaw_q.extend(self.link.audio)
                    self.link.audio.clear()
                return res

            self.link.answers = _tapped_answers
            if self.args.audio and getattr(self.link.p, "ser", None) is not None:
                try:
                    self.link.ok(fl.BAUD, struct.pack("<I", 230_400))
                    time.sleep(0.05)
                    self.link.p.baud(230_400)
                    self.link.hello(b"hiram_remote")
                    try:
                        self.link.ok(fl.AUDIO, b"\x02")
                        self.audio_mode = 2
                    except Exception:
                        self.link.ok(fl.AUDIO, b"\x01")
                        self.audio_mode = 1
                    self.audio_stream_active = True
                    self.audio_renew_at = time.monotonic()
                except Exception as exc:
                    print(f"[{time.strftime('%H:%M:%S')}] [usb] Audio restart after reopen skipped ({exc}).", file=sys.stderr)
            try:
                self.sync_clock_usb_locked(align_second=False)
            except Exception:
                pass
            self.aprs_cache_at = 0.0
            self.ui_timeouts = 0
            print(f"[{time.strftime('%H:%M:%S')}] [usb] Re-attached serial port {resolved} (session URL preserved).")
            sys.stdout.flush()
            return True
        except Exception as exc:
            print(f"[{time.strftime('%H:%M:%S')}] [usb] Waiting for serial port to return ({exc})...", file=sys.stderr)
            sys.stdout.flush()
            return False

    def enqueue_voice_tx(self, ulaw_bytes: bytes) -> None:
        """Append 6 kHz 8-bit µ-law voice bytes from WebSocket binary frame 0x03."""
        if not ulaw_bytes or not (self.voice_tx_active or self.voice_tx_accepting):
            return
        with self.voice_tx_lock:
            # Cap queue at 30 s (180,000 bytes) so full Voice Keyer clips never truncate
            if len(self.voice_tx_queue) + len(ulaw_bytes) > 180_000:
                del self.voice_tx_queue[: max(0, len(self.voice_tx_queue) + len(ulaw_bytes) - 180_000)]
            self.voice_tx_queue.extend(ulaw_bytes)

    def drain_audio_frames(self) -> tuple[list[bytes], list[bytes]]:
        """Drain live USB 12-bit linear PCM or µ-law RX audio blocks (or pace USB Polar Voice TX when transmitting)."""
        if self.demo or self.link is None or self.fl is None:
            return [], []
        if self.voice_tx_active:
            # Open-loop 6 kHz µ-law pacing via fire-and-forget `PHASED_IQ` subcmd 13 (239 B max = MAX_PAYLOAD).
            # TX-43 holds UART4 TX while keyed in real RF (!flea), so awaiting replies would stall on timeout!
            now_v = time.monotonic()
            consumed = int(max(0.0, now_v - self.voice_tx_start_ts) * 6000.0) if self.voice_tx_start_ts > 0.0 else 0
            est_used = max(0, self.voice_tx_bytes_sent - consumed)
            if est_used <= 220:
                want = max(0, min(239, 460 - est_used))
                with self.voice_tx_lock:
                    chunk = bytes(self.voice_tx_queue[:want])
                    if chunk:
                        del self.voice_tx_queue[: len(chunk)]
                if chunk:
                    with self.io_lock:
                        try:
                            self.link.send(PHASED_IQ, bytes([13]) + chunk)
                            self.voice_tx_bytes_sent += len(chunk)
                            self.voice_tx_ring_used = min(511, est_used + len(chunk))
                            self.voice_tx_last_ts = time.monotonic()
                        except (Exception, SystemExit):
                            pass
            return [], []
        # Always drain TCI PCM ring when in standby so switching Radio <-> Hiram Array is instantaneous (<20 ms)
        tci_samples = self.tci_rx.pop_pcm_samples() if (self.tci_rx.standby or self.tci_rx.active) else []
        if self.tci_rx.active and self.tci_rx.connected:
            # Drain & discard radio USB RX audio queues while Hiram Array TCI supplies RX audio
            while self._rx_raw_q:
                self._rx_raw_q.popleft()
            while self._rx_ulaw_q:
                self._rx_ulaw_q.popleft()
            wf_frames: list[bytes] = []
            audio_frames: list[bytes] = []
            if tci_samples:
                if self.tci_audio_clients_active:
                    self._tci_pcm_q.append(list(tci_samples))
                self.pcm_accum.extend(tci_samples)
                while len(self.pcm_accum) >= 1024:
                    blk = self.pcm_accum[:1024]
                    del self.pcm_accum[:512]
                    wf_frames.append(fft_radix2_mag_db(blk, wf_marker=self.wf_marker))
                if self.audio_enabled:
                    max_chunk = 960
                    for i in range(0, len(tci_samples), max_chunk):
                        chunk = tci_samples[i : i + max_chunk]
                        pcm = struct.pack(f"<{len(chunk)}h", *chunk)
                        audio_frames.append(bytes([AUDIO_FRAME_TYPE, 0]) + pcm)
            return audio_frames, wf_frames
        if not self.audio_stream_active:
            return [], []
        raw_pkts: list[bytes] = []
        ulaw_pkts: list[bytes] = []
        # Non-blocking io_lock acquire: when poll_state() is mid-UI readback, its own link.answers() tap
        # is already pushing live USB audio packets into _rx_raw_q/_rx_ulaw_q, so we never stall waiting!
        if self.io_lock.acquire(blocking=False):
            try:
                now = time.monotonic()
                if now - self.audio_renew_at >= 3.0:
                    try:
                        self.link.send(self.fl.AUDIO, bytes([self.audio_mode or 1]))
                        self.audio_renew_at = now
                    except Exception:
                        pass
                try:
                    self.link.answers()
                except Exception:
                    pass
            finally:
                self.io_lock.release()
        while self._rx_raw_q:
            raw_pkts.append(self._rx_raw_q.popleft())
        while self._rx_ulaw_q:
            ulaw_pkts.append(self._rx_ulaw_q.popleft())

        audio_samples: list[int] = []
        wf_frames: list[bytes] = []
        if raw_pkts:
            for pkt in raw_pkts:
                if len(pkt) <= 8:
                    continue
                # Gate 12-bit linear PCM on SQ_OPEN (bit 0) just like firmware Stream::Listen,
                # so HiramHub / closed squelch / SI4732 patch-load never stream idle ADC clicks.
                if (pkt[7] & 0x01) == 0:
                    if self.pcm_accum:
                        self.pcm_accum.clear()
                    continue
                samples = self.fl.raw12_decode(pkt[8:])
                if not samples:
                    continue
                if self.audio_enabled:
                    audio_samples.extend(samples)
                if self.tci_audio_clients_active:
                    self._tci_pcm_q.append(samples)
                self.pcm_accum.extend(samples)
                while len(self.pcm_accum) >= 1024:
                    blk = self.pcm_accum[:1024]
                    del self.pcm_accum[:512]
                    wf_frames.append(fft_radix2_mag_db(blk, wf_marker=self.wf_marker))
        if ulaw_pkts:
            for pkt in ulaw_pkts:
                if len(pkt) <= 4:
                    continue
                samples = self.fl.ulaw_decode(pkt[4:])
                if not samples:
                    continue
                if self.audio_enabled:
                    audio_samples.extend(samples)
                if self.tci_audio_clients_active:
                    self._tci_pcm_q.append(samples)
                self.pcm_accum.extend(samples)
                while len(self.pcm_accum) >= 1024:
                    blk = self.pcm_accum[:1024]
                    del self.pcm_accum[:512]
                    wf_frames.append(fft_radix2_mag_db(blk, wf_marker=self.wf_marker))

        # Coalesce audio samples into <= 960-sample (1922-byte) WS frames (stays well under 4096-byte relay limit)
        audio_frames: list[bytes] = []
        if wf_frames or audio_samples:
            self.last_rx_audio_ts = time.monotonic()
        if audio_samples:
            max_chunk = 960
            for i in range(0, len(audio_samples), max_chunk):
                chunk = audio_samples[i : i + max_chunk]
                pcm = struct.pack(f"<{len(chunk)}h", *chunk)
                audio_frames.append(bytes([AUDIO_FRAME_TYPE, 0]) + pcm)
        return audio_frames, wf_frames

    def read_cal(self) -> dict[str, Any]:
        if self.demo:
            t = time.monotonic() - self.demo_t0
            return {
                "slope_hz_lsb": 0.3612,
                "tone_hz": 1000.0 + 0.18 * math.sin(t * 0.25),
                "wspr_drift": self.demo_wspr_drift,
            }
        try:
            with self.io_lock:
                ans = self.link.ok(PHASED_IQ, bytes([11]))
            if len(ans) >= 6:
                slope_1e4, tone_dhz, wspr_drift = struct.unpack("<HHh", ans[:6])
                return {
                    "slope_hz_lsb": slope_1e4 / 10_000.0,
                    "tone_hz": tone_dhz / 10.0,
                    "wspr_drift": wspr_drift,
                }
        except Exception:
            pass
        return {}

    def poll_state(self) -> dict[str, Any]:
        # Real USB radio TX short-circuits MUST run before read_cal() so a 10 s cal refresh never blocks
        # on TX-43's silent UART4 during live Polar Voice TX or an active FT8 real-RF TX slot!
        if not self.demo:
            if self.voice_tx_active and self.last_state is not None:
                preserved = dict(self.last_state)
                preserved["spotting"] = self.spots.status_dict()
                return preserved
            if self.last_state is not None and not self.flea_only:
                ls_r9 = self.last_state.get("rad950") or {}
                ls_ft8 = self.last_state.get("ft8") or {}
                ft8_stg = str(ls_ft8.get("stage") or "idle")
                now_mono = time.monotonic()
                rx_audio_live = self.audio_stream_active and (now_mono - self.last_rx_audio_ts) < 0.35
                # Firmware MAX_TRIES=8: after the 8th TX finishes, tries==8 stays in stage="cq" during the
                # final RX listen slot and auto-stops at the next TX parity boundary without keying.
                # Also break out immediately if live RX audio is arriving past the pre-TX buffer drain
                # (proves TX-43 is not active, e.g. mid-TX low-battery or thermal sequencer cutoff).
                if ft8_stg != "idle" and int(ls_ft8.get("tries", 0)) < 8:
                    now_ms = int(time.time() * 1000)
                    cur_par = (now_ms // 15000) % 2
                    slot_now_ms = now_ms % 15000
                    tx_par = int(ls_ft8.get("parity", 0)) & 1
                    # Pre-TX guard: skip UART4 polling in the final 900 ms before our TX parity slot
                    # starts so an in-flight ui_text() cannot cross into TX-43 silence and stall ~11 s.
                    if cur_par != tx_par and slot_now_ms >= 14100:
                        preserved = dict(self.last_state)
                        f8_p = dict(ls_ft8)
                        f8_p["slot_ms"] = slot_now_ms
                        preserved["ft8"] = f8_p
                        if ls_r9.get("utc"):
                            preserved["clock"] = time.strftime("%H:%M:%S", time.gmtime())
                        preserved["spotting"] = self.spots.status_dict()
                        return preserved
                    # Active TX window: start at 0 ms (not 350 ms) so polls at the slot boundary never
                    # slip into TX-43 silence; exit early if live RX audio resumes past 1200 ms.
                    if cur_par == tx_par and slot_now_ms <= 13250 and not (rx_audio_live and slot_now_ms >= 1200):
                        preserved = dict(self.last_state)
                        r9_p = dict(ls_r9)
                        r9_p["tx"] = 1
                        preserved["rad950"] = r9_p
                        f8_p = dict(ls_ft8)
                        f8_p["slot_ms"] = slot_now_ms
                        preserved["ft8"] = f8_p
                        if ls_r9.get("utc"):
                            preserved["clock"] = time.strftime("%H:%M:%S", time.gmtime())
                        preserved["spotting"] = self.spots.status_dict()
                        return preserved
                # WSPR-2 real-RF 110.6 s TX window: short-circuit before read_cal()/ui_text() so TX-43's
                # silent UART4 never causes 6.9 s timeouts throughout a 2-minute beacon transmission.
                ls_wspr = self.last_state.get("wspr") or {}
                if ls_wspr.get("on") and ls_wspr.get("bcn"):
                    now_ms = int(time.time() * 1000)
                    cur_slot = now_ms // 120000
                    slot_now_ms = now_ms % 120000
                    ls_wait = int(ls_wspr.get("wait", 0))
                    entering_tx = (
                        self.last_wspr_slot >= 0
                        and cur_slot == self.last_wspr_slot + 1
                        and ls_wait == 0
                    )
                    if (
                        (cur_slot == self.wspr_tx_slot or entering_tx)
                        and 850 <= slot_now_ms <= 111800
                        and not (rx_audio_live and slot_now_ms >= 1800)
                    ):
                        self.wspr_tx_slot = cur_slot
                        preserved = dict(self.last_state)
                        r9_p = dict(ls_r9)
                        r9_p["tx"] = 1
                        preserved["rad950"] = r9_p
                        wp = dict(ls_wspr)
                        wp["slot_ms"] = slot_now_ms
                        preserved["wspr"] = wp
                        preserved["spotting"] = self.spots.status_dict()
                        return preserved
                # Scatter (MSK144 / ISCAT / JT4 / HSCW) real-RF TX window: short-circuit before read_cal()/ui_text()
                # so TX-43's silent UART4 never triggers 6.9 s timeouts or stalls T/R waterfall recovery.
                ls_scat = self.last_state.get("scatter") or {}
                if self.scatter_burst_until > now_mono and not rx_audio_live:
                    preserved = dict(self.last_state)
                    r9_p = dict(ls_r9)
                    r9_p["tx"] = 1
                    preserved["rad950"] = r9_p
                    if ls_scat:
                        sc_p = dict(ls_scat)
                        sc_p["tx"] = 1
                        preserved["scatter"] = sc_p
                    preserved["spotting"] = self.spots.status_dict()
                    return preserved
                if self.last_screen_id == "rad950.scatter" and ls_scat.get("arm"):
                    sub = int(ls_scat.get("sub", 0)) % 7
                    is_jt4 = 3 <= sub <= 5
                    period_ms = 60000 if is_jt4 else 15000
                    tx_end_ms = 47600 if is_jt4 else 14350
                    now_ms = int(time.time() * 1000)
                    cur_par = (now_ms // period_ms) % 2
                    slot_now_ms = now_ms % period_ms
                    tx_par = int(ls_scat.get("odd", 0)) & 1
                    if cur_par == tx_par and slot_now_ms <= tx_end_ms and not (rx_audio_live and slot_now_ms >= 900):
                        preserved = dict(self.last_state)
                        r9_p = dict(ls_r9)
                        r9_p["tx"] = 1
                        r9_p["slot_ms"] = slot_now_ms
                        preserved["rad950"] = r9_p
                        sc_p = dict(ls_scat)
                        sc_p["tx"] = 1
                        preserved["scatter"] = sc_p
                        preserved["spotting"] = self.spots.status_dict()
                        return preserved

        # Only query live calibration every poll on Doppler/WSPR/RFI screens; otherwise cache for 10 s
        # to minimize USB io_lock hold time during live 12-bit PCM audio streaming.
        now_m = time.monotonic()
        need_live_cal = self.demo or self.last_screen_id in ("rad950.doppler", "rfi") or (now_m - self.cal_cache_at >= 10.0)
        if need_live_cal:
            cal = self.read_cal()
            if cal:
                self.cal_cache = cal
                self.cal_cache_at = now_m
        else:
            cal = self.cal_cache
        if self.demo:
            t = time.monotonic() - self.demo_t0
            df = 0.18 * math.sin(t * 0.25)
            return {
                "type": "state",
                "station_name": self.station_name,
                "call": self.args.call or "NQ6N",
                "grid": self.args.grid or "CM87",
                "allow_tx": self.allow_tx,
                "flea_only": self.flea_only,
                "mode": self.demo_mode,
                "screen_id": self.demo_mode,
                "freq_hz": self.demo_freq_hz,
                "status_line": f"DEMO · {self.demo_mode} · {self.demo_freq_hz / 1e6:.6f} MHz",
                "ui_lines": [
                    f"Mode      : {self.demo_mode}",
                    f"Dial      : {self.demo_freq_hz / 1e6:.6f} MHz",
                    f"TX Policy : {'TX ARMED' if self.allow_tx else ('FLEA 0V' if self.flea_only else 'RX ONLY')}",
                    f"REG_40    : {cal['slope_hz_lsb']:.4f} Hz/LSB",
                    f"ToneCal   : {cal['tone_hz']:.2f} Hz",
                ],
                "ssb": {"sb": "USB", "bw": 2, "cessb": 1, "pwr": 0, "mic": 10, "gate": 10, "tx": 0},
                "cw": {"wpm": 20, "rx_wpm": 18, "tune": 0, "prac": 0, "tx": 0},
                "rad950": {"page": "FT8", "clk": "gps", "utc": 1, "ssb": 1, "rx": 4, "saved": 12, "tx": 0},
                "iono": {"tone_hz": cal["tone_hz"], "df_hz": df},
                "sat": {"state": "ready", "passes": 3, "name": "RS-44", "down": "145.965", "up": "435.640", "trim": 0},
                "phased": {"on": 0, "bt": 0, "rate": 1000, "pkts": int(t * 50), "ref": 1, "rms": 420},
                "rfi": {"state": "scan", "khz": 14074, "rssi": -92, "pk": -78, "flr": -105},
                "cal": cal,
            }

        if self.radio is None:
            with self.io_lock:
                self._reopen_usb_port_locked()
            if self.radio is None:
                if self.last_state:
                    preserved = dict(self.last_state)
                    preserved["status_line"] = f"USB disconnected — waiting for {self.port_desc}..."
                    return preserved
                return {
                    "type": "state",
                    "station_name": self.station_name,
                    "allow_tx": self.allow_tx,
                    "flea_only": self.flea_only,
                    "mode": "Offline",
                    "screen_id": "Offline",
                    "status_line": f"USB disconnected — waiting for {self.port_desc}...",
                    "cal": cal,
                }

        raw_lines: list[str] = []
        screen_id = "Unknown"
        screen_title = ""
        status_line = ""
        toast = ""
        freq_hz = 0
        call = self.args.call or self.radio_call
        grid = self.args.grid or ""
        state: dict[str, Any] = {
            "type": "state",
            "station_name": self.station_name,
            "allow_tx": self.allow_tx,
            "flea_only": self.flea_only,
            "cal": cal,
        }
        radio_clock = ""
        radio_gps = "off"
        try:
            with self.io_lock:
                ui_text = self.radio.ui_text()
            cw_mem_mode = False
            for line in ui_text.splitlines():
                line = line.strip()
                if not line:
                    continue
                raw_lines.append(line)
                kv = parse_kv_line(line)
                if line.startswith("screen ") or line.startswith("scr "):
                    screen_id = line.split()[1].strip('"')
                    if kv.get("title"):
                        screen_title = kv["title"]
                elif line.startswith("state ") or line.startswith("st "):
                    status_line = line
                elif line.startswith("bar "):
                    if kv.get("call") and not call:
                        call = kv["call"]
                    if kv.get("clock"):
                        radio_clock = kv["clock"]
                    if kv.get("gps"):
                        radio_gps = kv["gps"]
                    if "battery" in kv:
                        try:
                            b_val = int(kv["battery"])
                            if 0 <= b_val <= 100:
                                state["battery"] = b_val
                        except ValueError:
                            pass
                    if "lpm" in kv:
                        state["lpm"] = kv["lpm"] not in ("0", "false", "off", "")
                    if "low" in kv:
                        state["batt_low"] = kv["low"] not in ("0", "false", "off", "")
                    if "cutoff" in kv:
                        state["batt_cutoff"] = kv["cutoff"] not in ("0", "false", "off", "")
                elif line.startswith("hints "):
                    if '"MENU" "Edit"' in line or '"V/M" "Func"' in line:
                        cw_mem_mode = True
                elif line.startswith("toast "):
                    parts = re.findall(r'"([^"]*)"', line[6:])
                    toast = ": ".join(p for p in parts if p) if parts else line[6:].strip('"')
                elif line.startswith("rtssb "):
                    freq_hz = int(kv.get("freq10", "0")) * 10
                    state["ssb"] = {
                        "sb": kv.get("sb", "USB"),
                        "bw": int(kv.get("bw", "4")),
                        "cessb": int(kv.get("cessb", "1")),
                        "pwr": int(kv.get("pwr", "1")),
                        "mic": int(kv.get("mic", "10")),
                        "gate": int(kv.get("gate", "12")),
                        "tx": int(kv.get("tx", "0")) or (1 if self.voice_tx_active else 0),
                        "atten": int(kv.get("atten", "0")),
                        "atten_idx": self.ssb_atten_idx,
                        "notch": int(kv.get("notch", "0")),
                        "notch_hz": int(kv.get("notch_hz", "0")),
                        "corr": int(kv.get("corr", "0")),
                        "shift": int(kv.get("shift", "0")),
                        "agc": int(kv.get("agc", "1")),
                        "nr": int(kv.get("nr", "0")),
                        "step_hz": int(kv.get("step", "1000")),
                        "usb_voice_tx": 1 if self.voice_tx_active else 0,
                    }
                elif line.startswith("rtcw "):
                    freq_hz = int(kv.get("freq10", "0")) * 10
                    state["cw"] = {
                        "wpm": int(kv.get("wpm", "20")),
                        "rx_wpm": int(kv.get("rx_wpm", "0")),
                        "bw_idx": int(kv.get("bw500", "2")),
                        "tune": int(kv.get("tune", "0")),
                        "err": int(kv.get("err", kv.get("tune", "0"))),
                        "pitch": int(kv.get("pitch", "700")),
                        "atten": int(kv.get("atten", "0")),
                        "atten_idx": self.cw_atten_idx,
                        "rxdsp": int(kv.get("rxdsp", "0")),
                        "notch": int(kv.get("notch", "0")),
                        "corr": int(kv.get("corr", "0")),
                        "skim_on": int(kv.get("skim", "1")),
                        "prac": int(kv.get("prac", "0")),
                        "tx": int(kv.get("tx", "0")),
                        "key": int(kv.get("key", "0")),
                        "pwr": self.cw_power_cached,
                        "step_hz": self.cw_step_hz or 100,
                        "shift_hz": self.cw_shift_hz,
                        "agc": self.cw_agc,
                        "nr": self.cw_nr,
                        "mem_mode": 0,
                        "rx_text": "",
                        "skim": [],
                    }
                elif line.startswith("rx text=") and "cw" in state:
                    state["cw"]["rx_text"] = line.split('text="', 1)[1].rstrip('"') if 'text="' in line else ""
                elif line.startswith("skim ") and "cw" in state:
                    hz_v = int(kv.get("hz", "0"))
                    txt_v = line.split('text="', 1)[1].rstrip('"') if 'text="' in line else ""
                    state["cw"]["skim"].append({"hz": hz_v, "text": txt_v})
                elif line.startswith("rad950 "):
                    parts = line.split()
                    page = parts[1] if len(parts) > 1 else "Operate"
                    if "dial" in kv and kv["dial"].isdigit():
                        freq_hz = int(kv["dial"]) * 10
                    if not self.args.call and kv.get("call") and kv["call"] != "-":
                        call = kv["call"]
                    state["rad950"] = {
                        "page": page,
                        "clk": kv.get("clk", "none"),
                        "utc": int(kv.get("utc", "0")),
                        "unc": int(kv.get("unc", "9999")),
                        "ota_l": int(kv.get("ota_l", "0")),
                        "ssb": int(kv.get("ssb", "0")),
                        "rx": int(kv.get("rx", "0")),
                        "saved": int(kv.get("saved", "0")),
                        "tx": int(kv.get("tx", "0")),
                        "pwr": int(kv.get("pwr", "0")),
                        "bw": int(kv.get("bw", "1")),
                        "mon": int(kv.get("mon", "0")),
                        "slot_ms": int(kv.get("slot_ms", "0")),
                        "notice": kv.get("notice", ""),
                        "aux_m": int(kv["aux_m"]) if "aux_m" in kv and kv["aux_m"].isdigit() else -1,
                        "aux_n": int(kv.get("aux_n", "0")),
                        "aux_rx": kv.get("aux_rx", ""),
                        "wwv_on": int(kv.get("wwv_on", "0")),
                        "wwv_p": int(kv.get("wwv_p", "0")),
                        "wwv_s": int(kv.get("wwv_s", "0")),
                        "wwv_tk": int(kv.get("wwv_tk", "0")),
                        "wwv_rat": int(kv.get("wwv_rat", "0")),
                        "wwv_car": kv.get("wwv_car", ""),
                    }
                elif line.startswith("rad950_qso "):
                    peer_c = kv.get("peer", "").strip().upper()
                    if peer_c and peer_c != "-":
                        g = kv.get("grid", "").strip().upper()
                        dial_hz = int(kv.get("dial", "0")) * 10
                        state.setdefault("radio_qsos", []).append({
                            "seq": int(kv.get("seq", "0")),
                            "ts_utc": int(kv.get("ts", "0")) or int(time.time()),
                            "call": peer_c,
                            "grid": clean_grid(g),
                            "freq_hz": dial_hz,
                            "band": band_label_hz(dial_hz),
                            "mode": "FT8",
                            "rst_sent": f"{int(kv.get('rx', '0')):+d}",
                            "rst_rcvd": f"{int(kv.get('tx', '0')):+d}",
                            "source": "radio_flash",
                        })
                elif line.startswith("ft8 "):
                    state["ft8"] = {
                        "on": int(kv.get("on", "1")),
                        "stage": kv.get("stage", "idle"),
                        "hz": int(kv.get("hz", "900")),
                        "rows": int(kv.get("rows", "0")),
                        "slot_ms": int(kv.get("slot_ms", "0")),
                        "tries": int(kv.get("tries", "0")),
                        "parity": int(kv.get("par", "0")),
                        "auto": int(kv.get("auto", "0")),
                        "auto_s": int(kv.get("auto_s", "0")),
                        "activity": int(kv.get("act", "0")),
                        "qsy": int(kv.get("qsy", "0")),
                        "fd_n": int(kv.get("fd_n", "1")),
                        "fd_c": int(kv.get("fd_c", "1")),
                        "fd_s": int(kv.get("fd_s", "18")),
                        "ru_st": int(kv.get("ru_st", "12")),
                        "ru_ser": int(kv.get("ru_ser", "1")),
                        "ru_off": int(kv.get("ru_off", "0")),
                        "peer": kv.get("peer", ""),
                        "peer_exch": kv.get("exch", ""),
                        "txmsg": kv.get("txmsg", ""),
                        "cal_hz": int(kv["cal_hz"]) if "cal_hz" in kv else None,
                        "cal_snr": int(kv["cal_snr"]) if "cal_snr" in kv else None,
                        "cal_busy": int(kv.get("cal_busy", "0")),
                    }
                elif line.startswith("ft8_row "):
                    m_ft = re.match(r'^ft8_row\s+(\d+)\s+(-?\d+)dB\s+(\d+)Hz\s+"([^"]*)"', line)
                    if m_ft:
                        state.setdefault("ft8_rows", []).append({
                            "idx": int(m_ft.group(1)),
                            "snr": int(m_ft.group(2)),
                            "hz": int(m_ft.group(3)),
                            "text": m_ft.group(4),
                        })
                elif line.startswith("wspr "):
                    cur_wspr_slot = int(time.time()) // 120
                    self.last_wspr_slot = cur_wspr_slot
                    if state.get("rad950", {}).get("tx"):
                        self.wspr_tx_slot = cur_wspr_slot
                    state["wspr"] = {
                        "on": int(kv.get("on", "1")),
                        "bcn": int(kv.get("bcn", "0")),
                        "hz": int(kv.get("hz", "1500")),
                        "dbm": int(kv.get("dbm", "27")),
                        "duty": kv.get("duty", "20%"),
                        "rows": int(kv.get("rows", "0")),
                        "slot_ms": int(kv.get("slot_ms", "0")),
                        "tx_n": int(kv.get("tx_n", "0")),
                        "drift": int(kv.get("drift", "0")),
                        "mon": int(kv.get("mon", "0")),
                        "wait": int(kv.get("wait", "0")),
                        "cal_busy": int(kv.get("cal_busy", "0")),
                    }
                elif line.startswith("wspr_row "):
                    m_w = re.match(r'^wspr_row\s+(\d+)\s+(\S+)\s+(\S+)\s+(\d+)dBm\s+(-?\d+)dB\s+(\d+)Hz(?:\s+drift=(-?\d+))?', line)
                    if m_w:
                        state.setdefault("wspr_rows", []).append({
                            "idx": int(m_w.group(1)),
                            "call": m_w.group(2),
                            "grid": m_w.group(3),
                            "dbm": int(m_w.group(4)),
                            "snr": int(m_w.group(5)),
                            "hz": int(m_w.group(6)),
                            "drift": int(m_w.group(7)) if m_w.group(7) is not None else 0,
                        })
                elif line.startswith("scatter "):
                    state["scatter"] = {
                        "sub": int(kv.get("sub", "0")),
                        "band_idx": int(kv.get("band_idx", "0")),
                        "odd": int(kv.get("odd", "0")),
                        "arm": int(kv.get("arm", "0")),
                        "mon": int(kv.get("mon", "0")),
                        "tx": int(kv.get("tx", "0")),
                        "msg": kv.get("msg", ""),
                    }
                elif line.startswith("rad950_peer "):
                    m_p = re.match(r'^rad950_peer\s+(\S+)\s+(\S+)\s+(-?\d+)dB', line)
                    if m_p:
                        state.setdefault("rad950_peers", []).append({
                            "call": m_p.group(1),
                            "grid": m_p.group(2),
                            "snr": int(m_p.group(3)),
                        })
                elif line.startswith("rad950_msg "):
                    m_m = re.match(r'^rad950_msg\s+(\S+)\s+(\S+)\s+"([^"]*)"', line)
                    if m_m:
                        state.setdefault("rad950_msgs", []).append({
                            "dir": m_m.group(1),
                            "status": m_m.group(2),
                            "text": m_m.group(3),
                        })
                elif line.startswith("phased "):
                    state["phased"] = {
                        "on": int(kv.get("on", "0")),
                        "bt": int(kv.get("bt", "0")),
                        "rate": int(kv.get("rate", "0")),
                        "pkts": int(kv.get("pkts", "0")),
                        "ref": int(kv.get("ref", "0")),
                        "rms": int(kv.get("rms", "0")),
                    }
                elif line.startswith("rfi "):
                    khz = int(kv.get("khz", "0"))
                    freq_hz = khz * 1000
                    state["rfi"] = {
                        "state": kv.get("state", "scan"),
                        "range": kv.get("range", ""),
                        "step": kv.get("step", ""),
                        "count": int(kv.get("count", "0")),
                        "idx": int(kv.get("idx", "0")),
                        "harm": kv.get("harm", "1x"),
                        "khz": khz,
                        "rssi": int(kv.get("rssi", "0")),
                        "pk": int(kv.get("pk", "0")),
                        "flr": int(kv.get("flr", "0")),
                    }
                elif line.startswith("sat "):
                    state.setdefault("sat", {}).update({
                        "state": kv.get("state", ""),
                        "done": int(kv.get("done", "0")),
                        "all": int(kv.get("all", "0")),
                        "passes": int(kv.get("passes", "0")),
                        "alarm": int(kv.get("alarm", "0")),
                        "min_el": int(kv.get("min_el", "10")),
                    })
                elif line.startswith("pass "):
                    m_name = re.match(r'^pass\s+"([^"]*)"', line)
                    state.setdefault("sat", {}).update({
                        "name": m_name.group(1) if m_name else "",
                        "down": kv.get("down", ""),
                        "up": kv.get("up", ""),
                        "tone": kv.get("tone", "0.0"),
                        "hd": int(kv.get("hd", "0")),
                        "trim": int(kv.get("trim", "0")),
                        "tp": int(kv.get("tp", "1")),
                        "power": int(kv.get("power", "0")),
                        "uhf_only": int(kv.get("uhf_only", "0")),
                        "up_now": int(kv.get("up_now", "0")),
                        "max": int(kv.get("max", "0")),
                    })
                elif line.startswith("sat_look "):
                    state.setdefault("sat", {}).update({
                        "az": int(kv.get("az", "0")),
                        "el": int(kv.get("el", "0")),
                        "daz": int(kv.get("daz", "0")),
                        "mag": int(kv.get("mag", "-1")),
                        "sun_a": int(kv.get("sun_a", "999")),
                        "sun_u": int(kv.get("sun_u", "999")),
                        "aos": int(kv.get("aos", "0")),
                        "los": int(kv.get("los", "0")),
                        "now": int(kv.get("now", "0")),
                        "tmax": int(kv.get("tmax", "0")),
                        "rssi": int(kv.get("rssi", "-127")),
                        "open": int(kv.get("open", "0")),
                        "lin": int(kv.get("lin", "0")),
                        "ntp": int(kv.get("ntp", "1")),
                        "arm_tone": kv.get("arm", "0.0"),
                        "keyed": int(kv.get("keyed", "0")),
                    })
                elif line.startswith("sat_nom "):
                    tps_raw = kv.get("tps", "")
                    tps_list = []
                    for item in tps_raw.split("|"):
                        if ":" in item:
                            tid, tname = item.split(":", 1)
                            tps_list.append({"id": int(tid), "name": tname})
                    state.setdefault("sat", {}).update({
                        "dn_nom": kv.get("dn", ""),
                        "up_nom": kv.get("up", ""),
                        "tps": tps_list,
                    })
                elif line.startswith("sat_arc "):
                    m_arc = re.match(r'^sat_arc\s+"([^"]*)"', line)
                    if m_arc:
                        pts = []
                        for pair in m_arc.group(1).split(","):
                            if ":" in pair:
                                a_s, e_s = pair.split(":", 1)
                                pts.append([int(a_s), int(e_s)])
                        state.setdefault("sat", {})["arc"] = pts
                elif line.startswith("sat_pass "):
                    m_sp = re.match(r'^sat_pass\s+(\d+)\s+"([^"]*)"(.*)$', line)
                    if m_sp:
                        pkv = parse_kv_line(m_sp.group(3))
                        state.setdefault("sat", {}).setdefault("pass_list", []).append({
                            "idx": int(m_sp.group(1)),
                            "name": m_sp.group(2),
                            "up": int(pkv.get("up", "0")),
                            "aos": int(pkv.get("aos", "0")),
                            "los": int(pkv.get("los", "0")),
                            "max": int(pkv.get("max", "0")),
                            "dur": int(pkv.get("dur", "0")),
                            "lin": int(pkv.get("lin", "0")),
                            "sel": int(pkv.get("sel", "0")),
                            "bell": int(pkv.get("bell", "0")),
                        })
                elif line.startswith("row ") and "sat" in state:
                    m_r = re.match(r'^row\s+(\d+)\s+"([^"]*)"\s+"([^"]*)"(.*)$', line)
                    if m_r:
                        state["sat"].setdefault("rows", []).append({
                            "n": int(m_r.group(1)),
                            "name": m_r.group(2),
                            "val": m_r.group(3),
                            "sel": " sel" in m_r.group(4),
                        })
            if "cw" in state:
                state["cw"]["mem_mode"] = 1 if cw_mem_mode else 0
            if radio_clock:
                state["clock"] = radio_clock
            self.ui_timeouts = 0
            self.poll_ok_seq += 1
            # Periodic USB NTP clock keep-alive (every 10 min, well within 33-min 50 ppm holdover budget).
            # Never sync while any TX is active (TX-43 holds UART4 silent and would skew the timestamp by seconds!).
            any_tx_now = bool(
                self.voice_tx_active
                or state.get("rad950", {}).get("tx")
                or state.get("ssb", {}).get("tx")
                or state.get("cw", {}).get("tx")
            )
            if (
                self.auto_usb_clock
                and not self.in_transition
                and not any_tx_now
                and radio_gps != "fix"
                and not state.get("rad950", {}).get("wwv_on")
                and (self.last_usb_clock_sync == 0.0 or (time.monotonic() - self.last_usb_clock_sync) >= 600.0)
            ):
                try:
                    with self.io_lock:
                        self.sync_clock_usb_locked(align_second=True)
                except (Exception, SystemExit):
                    pass
        except (Exception, SystemExit) as exc:
            # TX-43 holds UART4 silent while keyed in real RF; preserve last_state instead of broadcasting a
            # blank "Unknown" state (which would yank the browser to Hub, flicker TX waterfall & mute audio).
            last_st = self.last_state or {}
            last_ft8_stg = str((last_st.get("ft8") or {}).get("stage") or "idle")
            was_tx = bool(
                self.voice_tx_active
                or (last_st.get("rad950") or {}).get("tx")
                or (last_st.get("ssb") or {}).get("tx")
                or (last_st.get("cw") or {}).get("tx")
                or last_ft8_stg != "idle"
                or (last_st.get("wspr") or {}).get("bcn")
            )
            is_no_answer = "no answer" in str(exc).lower()
            if self._is_serial_disconnect(exc):
                with self.io_lock:
                    self._reopen_usb_port_locked()
                if self.last_state:
                    preserved = dict(self.last_state)
                    preserved["status_line"] = f"USB reconnecting ({self.port_desc})..."
                    return preserved
            if was_tx and self.last_state and is_no_answer:
                self.ui_timeouts += 1
                # Do NOT tear down or baud-probe UART4 while we are inside an expected FT8/WSPR TX-43
                # silence window — only attempt baud recovery if timeouts persist past TX unkey.
                now_ms_t = int(time.time() * 1000)
                ls_f8_t = last_st.get("ft8") or {}
                in_ft8_tx_win = (
                    last_ft8_stg != "idle"
                    and ((now_ms_t // 15000) % 2) == (int(ls_f8_t.get("parity", 0)) & 1)
                    and (now_ms_t % 15000) <= 13500
                )
                if self.ui_timeouts >= 2 and not in_ft8_tx_win:
                    with self.io_lock:
                        if self._recover_usb_baud_locked():
                            self.ui_timeouts = 0
                preserved = dict(self.last_state)
                if isinstance(preserved.get("rad950"), dict) and (last_ft8_stg != "idle" or (last_st.get("wspr") or {}).get("bcn")):
                    r9 = dict(preserved["rad950"])
                    r9["tx"] = 1
                    preserved["rad950"] = r9
                if isinstance(preserved.get("ft8"), dict) and last_ft8_stg != "idle":
                    f8 = dict(preserved["ft8"])
                    f8["slot_ms"] = int((time.time() * 1000) % 15000)
                    preserved["ft8"] = f8
                if (last_st.get("rad950") or {}).get("utc"):
                    preserved["clock"] = time.strftime("%H:%M:%S", time.gmtime())
                return preserved
            raw_lines.append(f"UI read warning: {exc}")
            self.ui_timeouts += 1
            if is_no_answer and self.last_state and self.ui_timeouts < 3:
                return dict(self.last_state)
            if self.ui_timeouts >= 2 and is_no_answer:
                with self.io_lock:
                    if self._recover_usb_baud_locked():
                        self.ui_timeouts = 0
                    elif self.ui_timeouts >= 4:
                        self._reopen_usb_port_locked()
            post_error_to_cf(self.base_url, self.session_id, screen_id, f"poll_state: {exc}", traceback.format_exc())

        # Only report Iono Doppler when on the Doppler screen (and only lock delta-f near 1000 Hz WWV/CHU beat)
        if screen_id == "rad950.doppler":
            tone_hz = float(cal.get("tone_hz") or 0.0) if cal else 0.0
            locked = 950.0 <= tone_hz <= 1050.0
            df_hz = round(tone_hz - 1000.0, 3) if locked else None
            vz_mps = round((-299_792_458.0 * df_hz) / (2.0 * max(freq_hz, 1_000_000)), 2) if (df_hz is not None and freq_hz > 0) else None
            state["iono"] = {
                "tone_hz": tone_hz if locked else 0.0,
                "df_hz": df_hz,
                "vz_mps": vz_mps,
                "locked": locked,
                "wwv_car": state.get("rad950", {}).get("wwv_car", ""),
            }

        mode_label_map = {
            "rtssb": "SSB",
            "rtcw": "CW",
            "rfi": "RFI Hunter",
            "SatList": "Satellites",
            "SatPass": "Satellites",
            "SatPoint": "Satellites",
            "SatKeyed": "Satellites",
            "SatAlarm": "Satellites",
            "SatOptions": "Satellites",
            "HiramHub": "Hiram Hub",
            "HiramLab": "Hiram Lab",
            "Contest": "Contest",
            "Phased": "Phased",
            "Aprs": "APRS",
            "AprsSent": "APRS",
            "AprsTraffic": "APRS",
            "Map": "APRS",
            "Msgs": "APRS",
            "Compose": "APRS",
            "QuickMsgs": "APRS",
            "Contacts": "APRS",
            "AutoReply": "APRS",
            "SmartBeacon": "APRS",
            "rad950.scatter": "Scatter MS",
            "rad950.aux_tx": "Digital QSO",
            "rad950.doppler": "Iono Doppler",
        }
        mode_label = mode_label_map.get(screen_id) or (screen_title if screen_title else screen_id)
        if screen_id == "rad950.operate" and screen_title:
            mode_label = "JS8Call" if screen_title.upper() == "JS8" else screen_title

        self.last_mode = mode_label
        self.last_screen_id = screen_id
        state["call"] = call
        state["grid"] = grid
        state["mode"] = mode_label
        if screen_id == "HiramHub":
            if '"SIDE2" "Lab"' in ui_text:
                self.detected_flavour = "lab"
            elif '"#" "APRS"' in ui_text:
                self.detected_flavour = "standard"
        elif screen_id in ("rfi", "HiramLab"):
            self.detected_flavour = "lab"
        elif screen_id in APRS_SCREEN_IDS:
            self.detected_flavour = "standard"
        elif screen_id == "HiramSat":
            self.detected_flavour = "sat"
        state["flavour"] = getattr(self, "detected_flavour", "")
        state["screen_id"] = screen_id
        state["screen_title"] = screen_title
        state["freq_hz"] = freq_hz
        state["band"] = band_label_hz(freq_hz)
        state["tx_ok"] = freq_hz >= 18_000_000 if freq_hz > 0 else False
        state["status_line"] = status_line
        state["audio_codec"] = "pcm12" if self.audio_mode == 2 else ("ulaw8" if self.audio_mode == 1 else "off")
        state["audio_dr_db"] = 72 if self.audio_mode == 2 else (38 if self.audio_mode == 1 else 0)
        state["transitioning"] = bool(self.in_transition or time.monotonic() < self.transition_until)
        r9 = state.get("rad950") or {}
        usb_age_s = int(time.monotonic() - self.last_usb_clock_sync) if self.last_usb_clock_sync > 0 else None
        usb_fresh = usb_age_s is not None and usb_age_s < 2000
        raw_clk = str(r9.get("clk") or "")
        wwv_active = bool(r9.get("wwv_on"))
        if wwv_active:
            eff_src = "wwv_listen"
        elif raw_clk == "gps":
            eff_src = "gps"
        elif raw_clk == "hold":
            eff_src = "hold"
        elif raw_clk == "wwv":
            eff_src = "wwv"
        elif raw_clk == "ota":
            eff_src = "ota"
        elif raw_clk == "set":
            eff_src = "usb" if usb_fresh else "set"
        elif raw_clk == "none":
            eff_src = "ota_sweep" if (screen_id.startswith("rad950") and screen_id not in ("rad950.doppler", "rad950.aux_tx")) else "none"
        else:
            if radio_gps == "fix":
                eff_src = "gps"
            elif usb_fresh:
                eff_src = "usb"
            elif state.get("clock") and state["clock"] != "-":
                eff_src = "set"
            else:
                eff_src = "none"
        unc_ms = int(r9.get("unc", 9999)) if r9 else (55 if eff_src in ("gps", "usb") else 9999)
        state["clock_sync"] = {
            "src": eff_src,
            "utc_ready": bool(r9.get("utc", 0)) if r9 else (eff_src in ("gps", "usb", "wwv", "hold")),
            "unc_ms": unc_ms,
            "gps": radio_gps if "radio_gps" in locals() else "off",
            "auto_usb": self.auto_usb_clock,
            "usb_age_s": usb_age_s,
            "ota_locked": bool(r9.get("ota_l", 0)),
            "wwv_active": wwv_active,
            "wwv_preset": int(r9.get("wwv_p", 0)),
            "wwv_preset_name": WWV_PRESET_NAMES[int(r9.get("wwv_p", 0)) % len(WWV_PRESET_NAMES)],
            "wwv_secs": int(r9.get("wwv_s", 0)),
            "wwv_tick_locked": bool(r9.get("wwv_tk", 0)),
            "wwv_ratio_x10": int(r9.get("wwv_rat", 0)),
            "wwv_car": str(r9.get("wwv_car") or ""),
            "host_utc": int(time.time()),
        }
        rad_bw = int((state.get("rad950") or {}).get("bw", 1))
        if (
            (screen_id == "rtcw" and int((state.get("cw") or {}).get("bw_idx", 0)) >= 5)
            or (screen_id == "rtssb" and int((state.get("ssb") or {}).get("bw", 0)) >= 5)
            or (screen_id.startswith("rad950") and rad_bw == 2)
        ):
            self.wf_marker = 2
        elif screen_id.startswith("rad950") and rad_bw == 1:
            self.wf_marker = 3
        else:
            self.wf_marker = 1
        if self.spots.telnet is not None:
            self.spots.telnet.passband_khz = 4.0 if self.wf_marker == 2 else (3.0 if self.wf_marker == 3 else 2.5)
        if state.get("call") and not self.spots.pskr.call:
            self.spots.set_identity(call=str(state["call"]))
        if state.get("grid") and not self.spots.pskr.grid:
            self.spots.set_identity(grid=str(state["grid"]))
        self.spots.ingest_mcu_state(state)
        # Track recent callsign grids & SNRs + capture authoritative radio QSOs & live saved transitions
        my_c = str(state.get("call") or "").upper()
        for r in state.get("ft8_rows") or []:
            txt = str(r.get("text") or "").strip().upper()
            toks = txt.split()
            if len(toks) >= 2:
                sender = toks[1] if toks[0] != "CQ" else (toks[2] if len(toks) >= 3 and len(toks[1]) <= 4 and toks[1].isalpha() else toks[1])
                if len(sender) >= 3 and any(ch.isdigit() for ch in sender):
                    last_tok = toks[-1]
                    cg = clean_grid(last_tok)
                    if cg:
                        self.call_grid_seen[sender] = cg
                    prev_rx, prev_tx = self.call_snr_seen.get(sender, (None, None))
                    rx_snr = r.get("snr")
                    tx_snr = prev_tx
                    if my_c and toks[0] == my_c:
                        m_s = re.match(r"^R?([+-]\d{2})$", last_tok)
                        if m_s:
                            tx_snr = int(m_s.group(1))
                    self.call_snr_seen[sender] = (rx_snr if rx_snr is not None else prev_rx, tx_snr)

        for rq in state.get("radio_qsos") or []:
            qk = f"FLASH|{rq['seq']}|{rq['call']}|{rq['ts_utc']}"
            if qk not in self.seen_auto_qso_keys:
                self.seen_auto_qso_keys.add(qk)
                pwr_idx = min(2, max(0, int((state.get("rad950") or {}).get("pwr", 2))))
                cal_pwr = lookup_band_tx_power(rq.get("band") or rq.get("freq_hz") or state.get("band"), pwr_idx)
                rq_full = {
                    **rq,
                    "grid": clean_grid(rq.get("grid", "")) or self.call_grid_seen.get(rq["call"], ""),
                    "my_call": my_c,
                    "my_grid": clean_grid(str(state.get("grid") or "")),
                    "tx_pwr_w": cal_pwr[0] if cal_pwr else None,
                }
                self.session_auto_qsos.append(rq_full)

        ft8_st = state.get("ft8") or {}
        rad_st = state.get("rad950") or {}
        saved_now = int(rad_st.get("saved", 0)) if rad_st else 0
        stg_now = str(ft8_st.get("stage") or "idle").lower()
        peer_now = str(ft8_st.get("peer") or "").strip().upper()
        if peer_now:
            self.last_ft8_peer = peer_now
        qso_peer = peer_now or self.last_ft8_peer
        if qso_peer and (stg_now in ("rr73", "73") or (self.last_saved_count >= 0 and saved_now > self.last_saved_count)):
            bucket = int(time.time()) // 180
            qk = f"FT8|{qso_peer}|{state.get('band') or ''}|{bucket}"
            if qk not in self.seen_auto_qso_keys:
                self.seen_auto_qso_keys.add(qk)
                rx_s, tx_s = self.call_snr_seen.get(qso_peer, (None, None))
                pwr_idx = min(2, max(0, int(rad_st.get("pwr", 2))))
                cal_pwr = lookup_band_tx_power(state.get("band") or state.get("freq_hz"), pwr_idx)
                self.session_auto_qsos.append({
                    "ts_utc": int(time.time()),
                    "call": qso_peer,
                    "grid": clean_grid(self.call_grid_seen.get(qso_peer, "")),
                    "freq_hz": int(state.get("freq_hz") or 0),
                    "band": str(state.get("band") or ""),
                    "mode": "FT8",
                    "rst_sent": f"{rx_s:+d}" if rx_s is not None else "",
                    "rst_rcvd": f"{tx_s:+d}" if tx_s is not None else "",
                    "my_call": my_c,
                    "my_grid": clean_grid(str(state.get("grid") or "")),
                    "tx_pwr_w": cal_pwr[0] if cal_pwr else None,
                    "source": "auto_ft8",
                })
        if rad_st:
            self.last_saved_count = saved_now
        if self.session_auto_qsos:
            state["auto_qsos"] = self.session_auto_qsos[-20:]
        # Throttled APRS snapshot (every ~2.5 s while viewing APRS; never during active HF TX)
        any_tx_now = bool(
            (state.get("rad950") or {}).get("tx")
            or (state.get("cw") or {}).get("tx")
            or (state.get("ssb") or {}).get("tx")
            or self.voice_tx_active
        )
        want_aprs_poll = (screen_id in APRS_SCREEN_IDS or self.aprs_watch) and not any_tx_now
        if want_aprs_poll and (self.aprs_cache is None or (time.monotonic() - self.aprs_cache_at) >= 2.5):
            try:
                self.poll_aprs_snapshot_locked()
            except Exception:
                pass
        if self.aprs_cache is not None:
            state["aprs"] = self.aprs_cache
        self.tci_rx.sync_radio_state(freq_hz, any_tx_now)
        state["tci_rx"] = self.tci_rx.status_dict()
        state["tci_server"] = (
            self.tci_server.status_dict()
            if self.tci_server is not None
            else {
                "enabled": False,
                "running": False,
                "host": getattr(self.args, "tci_host", "0.0.0.0") or "0.0.0.0",
                "port": int(getattr(self.args, "tci_port", 0) or 50001),
                "url": "",
                "clients": 0,
                "audio_clients": 0,
                "tx_active": False,
                "error": "",
            }
        )
        state["spotting"] = self.spots.status_dict()
        state["ui_lines"] = raw_lines[:18]
        state["poll_ok_seq"] = self.poll_ok_seq
        state["audio_enabled"] = bool(self.audio_enabled)
        if toast:
            state["toast"] = toast
        self.last_state = state
        return state

    def demo_waterfall_frame(self) -> bytes:
        t = time.monotonic() - self.demo_t0
        bins = bytearray(WF_BINS)
        c1 = int(192 + 50 * math.sin(t * 0.4))
        c2 = int(110 + 18 * math.cos(t * 0.9))
        for i in range(WF_BINS):
            noise = 42 + int(16 * math.sin(i * 0.7 + t * 7.3)) + (secrets.randbelow(14))
            sig1 = int(155 * math.exp(-((i - c1) ** 2) / 14.0))
            sig2 = int(110 * math.exp(-((i - c2) ** 2) / 9.0))
            bins[i] = max(0, min(255, noise + sig1 + sig2))
        return bytes([WATERFALL_FRAME_TYPE, 0]) + bytes(bins)

    def execute_cmd(self, msg: dict[str, Any]) -> dict[str, Any]:
        cmd = str(msg.get("cmd") or "")
        if cmd == "tci_rx_set":
            return self.tci_rx.configure(msg)
        is_trans = cmd in ("switch_mode", "set_band") or (cmd == "scatter_set" and "band_idx" in msg)
        if is_trans:
            self.in_transition = True
        try:
            with self.io_lock:
                try:
                    return self._execute_cmd_locked(msg)
                except (Exception, SystemExit) as exc:
                    post_error_to_cf(self.base_url, self.session_id, self.last_mode, f"execute_cmd({cmd}): {exc}", traceback.format_exc(), {"cmd": cmd})
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Bridge error: {exc}"}
        finally:
            if is_trans:
                self.in_transition = False
                self.transition_until = time.monotonic() + (0.25 if cmd != "switch_mode" else 0.45)

    def _execute_cmd_locked(self, msg: dict[str, Any]) -> dict[str, Any]:
        cmd = str(msg.get("cmd") or "")

        # Emergency halt is ALWAYS allowed
        if cmd == "halt_tx":
            self.voice_tx_active = False
            self.scatter_burst_until = 0.0
            with self.voice_tx_lock:
                self.voice_tx_queue.clear()
            if not self.demo:
                try:
                    self.link.ok(0x38, b"")
                except (Exception, SystemExit):
                    pass
                try:
                    self.link.ok(PHASED_IQ, bytes([9, 0]))
                except (Exception, SystemExit):
                    pass
                try:
                    self.link.ok(PHASED_IQ, bytes([13]))
                except (Exception, SystemExit):
                    pass
                try:
                    self.link.ok(PHASED_IQ, bytes([17, 6, 0]))
                except (Exception, SystemExit):
                    pass
                try:
                    self.radio.press("0")
                except (Exception, SystemExit):
                    pass
            if isinstance(self.last_state, dict):
                if isinstance(self.last_state.get("rad950"), dict):
                    self.last_state["rad950"]["tx"] = 0
                if isinstance(self.last_state.get("ft8"), dict):
                    self.last_state["ft8"]["stage"] = "idle"
                if isinstance(self.last_state.get("wspr"), dict):
                    self.last_state["wspr"]["bcn"] = 0
            self.wspr_tx_slot = -1
            return {"type": "ack", "ok": True, "cmd": cmd, "message": "TX halted."}

        if cmd == "audio_enable":
            self.audio_enabled = bool(msg.get("enabled"))
            return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Audio {'enabled' if self.audio_enabled else 'muted'}."}

        if cmd == "refresh":
            return {"type": "ack", "ok": True, "cmd": cmd}

        if cmd == "switch_mode":
            mode = str(msg.get("mode") or "hub").lower()
            if self.demo:
                self.demo_mode = mode.upper()
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Switched to {self.demo_mode}"}
            def cur_screen() -> str:
                ui_txt = self.radio.ui_text()
                first = next((ln.strip() for ln in ui_txt.splitlines() if ln.strip()), "")
                if (first.startswith("screen ") or first.startswith("scr ")) and len(first.split()) > 1:
                    return first.split()[1].strip('"')
                return ""
            already_map = {"ssb": "rtssb", "cw": "rtcw", "rfi": "rfi", "hub": "HiramHub", "lab": "HiramLab"}
            cur_now = cur_screen()
            if mode == "aprs" and cur_now in APRS_SCREEN_IDS:
                self.aprs_watch = True
                try:
                    self.poll_aprs_snapshot_locked()
                except Exception:
                    pass
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Already in APRS on radio", "aprs": self.aprs_cache}
            self.aprs_watch = (mode == "aprs")
            want_scr = already_map.get(mode)
            if want_scr and cur_now.lower() == want_scr.lower():
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Already in {mode.upper()} on radio"}
            # Navigate cleanly back to HiramHub (stopping as soon as we arrive so we never bounce to Home)
            at_hub = False
            for _ in range(5):
                scr = cur_screen()
                if scr == "HiramHub":
                    at_hub = True
                    break
                if scr == "Text":
                    self.radio.press("BACK", long=True)
                else:
                    self.radio.press("BACK")
                time.sleep(0.20)
                if scr == "Home":
                    after_home = cur_screen()
                    if after_home == "HiramHub":
                        at_hub = True
                        break
                    if after_home == "Home":
                        return {
                            "type": "ack", "ok": False, "cmd": cmd,
                            "error": "Older Hiram firmware (pre-HiramHub) detected on Home screen — update firmware for 1-click mode switching.",
                        }
            if not at_hub and cur_screen() == "HiramHub":
                at_hub = True
            if not at_hub:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Could not reach Hiram Hub on radio."}
            hub_txt = self.radio.ui_text()
            if '"SIDE2" "Lab"' in hub_txt:
                self.detected_flavour = "lab"
            elif '"#" "APRS"' in hub_txt:
                self.detected_flavour = "standard"
            if mode in ("rfi", "lab") and getattr(self, "detected_flavour", "") == "standard":
                lbl = "RFI Hunter" if mode == "rfi" else "Hiram Lab"
                return {
                    "type": "ack", "ok": False, "cmd": cmd,
                    "needs_flavour": "lab", "flavour": "standard",
                    "error": f"{lbl} requires the Hiram Lab firmware build (Standard Hiram includes APRS instead). Flash Hiram Lab at /install/?flavour=lab.",
                }
            if mode == "aprs" and getattr(self, "detected_flavour", "") == "lab":
                return {
                    "type": "ack", "ok": False, "cmd": cmd,
                    "needs_flavour": "standard", "flavour": "lab",
                    "error": "APRS requires the Standard Hiram firmware build (Hiram Lab swaps APRS for RFI Hunter & Hiram Lab). Flash Standard Hiram at /install/?flavour=standard.",
                }
            if mode == "iono":
                # Iono Doppler moved into the Rad950/WSPR `#` Menu (logical item 12 = 3x UP from 0 on WSPR)
                self.radio.press("5")
                time.sleep(0.25)
                self.radio.press("#")
                time.sleep(0.15)
                for _ in range(3):
                    self.radio.press("UP")
                    time.sleep(0.08)
                self.radio.press("OK")
                return {"type": "ack", "ok": True, "cmd": cmd, "flavour": getattr(self, "detected_flavour", ""), "message": "Opened IONO DOPPLER on radio"}
            if mode != "hub":
                key = HUB_KEYS.get(mode)
                if not key:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Unknown Hiram mode: {mode}"}
                self.radio.press(key)
            return {"type": "ack", "ok": True, "cmd": cmd, "flavour": getattr(self, "detected_flavour", ""), "message": f"Opened {mode.upper()} on radio"}

        if cmd in ("key", "tx_key"):
            if cmd == "tx_key" and not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "TX disabled (RX-only mode)."}
            key_spec = str(msg.get("key") or "").strip()
            if not key_spec:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Missing key"}
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Key {key_spec}"}
            if ":" in key_spec:
                name, action = key_spec.split(":", 1)
                self.radio.press(name, long=(action == "long"))
            else:
                self.radio.press(key_spec)
            return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Sent key {key_spec}"}

        if cmd == "knob":
            steps = max(-50, min(50, int(msg.get("steps") or 0)))
            if self.demo:
                self.demo_freq_hz += steps * 1000
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Knob {steps:+d}"}
            self.radio.knob(steps)
            return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Knob {steps:+d}"}

        if cmd == "self_cal":
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Self-Cal complete (0.3612 Hz/LSB)"}
            # Key 9 in RTSSB, key 8 on digital/weak-signal screens
            ui_txt = self.radio.ui_text()
            key = "9" if "rtssb " in ui_txt else "8"
            self.radio.press(key)
            return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Triggered 1.5 s PA-off Self-Cal (key {key})"}

        if cmd == "set_band":
            band = str(msg.get("band") or "").strip()
            if not band:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Missing band"}
            if self.demo:
                for b_name, b_f, *_ in CW_BANDS:
                    if b_name.lower() == band.lower():
                        self.demo_freq_hz = b_f
                        break
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"[DEMO] Switched to {band}"}

            def _shortest_delta(cur_i: int, tgt_i: int, n: int) -> int:
                fwd = (tgt_i - cur_i) % n
                bwd = (cur_i - tgt_i) % n
                return fwd if fwd <= bwd else -bwd

            ui_txt = self.radio.ui_text()
            lines = [ln.strip() for ln in ui_txt.splitlines() if ln.strip()]
            first = lines[0] if lines else ""
            scr = first.split()[1].strip('"') if (first.startswith("screen ") or first.startswith("scr ")) and len(first.split()) > 1 else ""
            kv_all: dict[str, str] = {}
            for ln in lines:
                if ln.startswith(("rtssb ", "rtcw ", "rad950 ", "ft8 ", "wspr ")):
                    kv_all.update(parse_kv_line(ln))

            if scr == "rtssb":
                cur_f = int(kv_all.get("freq10", "0")) * 10
                target_hz = int(msg.get("freq_hz") or 0)
                tgt_i = next((i for i, b in enumerate(SSB_BANDS) if b[0].lower() == band.lower()), -1)
                if tgt_i < 0:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Unknown SSB band: {band}"}
                got_hz = 0
                try:
                    ans = self.link.ok(PHASED_IQ, bytes([18, tgt_i]))
                    got_hz = struct.unpack("<I", ans[:4])[0] if len(ans) >= 4 else SSB_BANDS[tgt_i][1]
                except (Exception, SystemExit):
                    pass
                if got_hz <= 0:
                    cur_i = next((i for i, b in enumerate(SSB_BANDS) if b[2] <= cur_f <= b[3]), 8)
                    delta = _shortest_delta(cur_i, tgt_i, len(SSB_BANDS))
                    if delta != 0:
                        self.radio.press("1")
                        time.sleep(0.08)
                        k = "DOWN" if delta > 0 else "UP"
                        for _ in range(abs(delta)):
                            self.radio.press(k)
                            time.sleep(0.05)
                        self.radio.press("MENU")
                        time.sleep(0.08)
                    got_hz = SSB_BANDS[tgt_i][1]
                # Optional exact calling-frequency fine-step (e.g. FreeDV 18.130 -> 18.118 MHz, 14.250 -> 14.236 MHz)
                b_min, b_max = SSB_BANDS[tgt_i][2], SSB_BANDS[tgt_i][3]
                if b_min <= target_hz <= b_max:
                    req_f = round(target_hz / 100) * 100
                    SSB_STEPS = [100, 500, 1000, 5000, 10000]
                    cur_step = int(kv_all.get("step", "1000"))
                    if cur_step not in SSB_STEPS:
                        cur_step = 1000
                    saved_step = cur_step
                    rem = req_f - got_hz
                    if rem != 0:
                        if rem % cur_step == 0 and abs(rem // cur_step) <= 45:
                            self.radio.knob(rem // cur_step)
                        else:
                            def _set_step(want: int) -> None:
                                nonlocal cur_step
                                if cur_step == want:
                                    return
                                presses = (SSB_STEPS.index(want) - SSB_STEPS.index(cur_step)) % len(SSB_STEPS)
                                for _ in range(presses):
                                    self.radio.press("0")
                                    time.sleep(0.045)
                                cur_step = want

                            for stp in (10000, 5000, 1000, 500, 100):
                                if abs(rem) >= stp:
                                    n_st = int(rem / stp)
                                    if n_st != 0:
                                        _set_step(stp)
                                        while n_st != 0:
                                            ck = max(-45, min(45, n_st))
                                            self.radio.knob(ck)
                                            time.sleep(0.04)
                                            n_st -= ck
                                            got_hz += ck * stp
                                            rem = req_f - got_hz
                            _set_step(saved_step)
                        got_hz = req_f
                return {
                    "type": "ack",
                    "ok": True,
                    "cmd": cmd,
                    "band": band,
                    "freq_hz": got_hz,
                    "message": f"Tuned to {band} ({got_hz / 1e6:.4f} MHz)",
                }

            if scr == "rtcw":
                cur_f = int(kv_all.get("freq10", "0")) * 10
                tgt_i = next((i for i, b in enumerate(CW_BANDS) if b[0].lower() == band.lower()), -1)
                if tgt_i < 0:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Unknown CW band: {band}"}
                try:
                    ans = self.link.ok(PHASED_IQ, bytes([18, tgt_i]))
                    got_hz = struct.unpack("<I", ans[:4])[0] if len(ans) >= 4 else CW_BANDS[tgt_i][1]
                    return {"type": "ack", "ok": True, "cmd": cmd, "band": band, "freq_hz": got_hz, "message": f"Tuned CW to {band}"}
                except (Exception, SystemExit):
                    pass
                cur_i = next((i for i, b in enumerate(CW_BANDS) if b[2] <= cur_f <= b[3]), 6)
                delta = _shortest_delta(cur_i, tgt_i, len(CW_BANDS))
                if delta == 0:
                    return {"type": "ack", "ok": True, "cmd": cmd, "band": band, "freq_hz": cur_f, "message": f"Already on {band}"}
                was_mem = any(('"MENU" "Edit"' in ln or '"V/M" "Func"' in ln) for ln in lines)
                if was_mem:
                    self.radio.press("VM")
                    time.sleep(0.08)
                self.radio.press("1")
                time.sleep(0.08)
                k = "DOWN" if delta > 0 else "UP"
                for _ in range(abs(delta)):
                    self.radio.press(k)
                    time.sleep(0.05)
                self.radio.press("MENU")
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                return {"type": "ack", "ok": True, "cmd": cmd, "band": band, "freq_hz": CW_BANDS[tgt_i][1], "message": f"Tuned CW to {band}"}

            # FT8 / JS8Call / WSPR / Scatter on rad950 screen
            cur_dial = int(kv_all.get("dial", "0")) * 10
            table = None
            if any(ln.startswith("wspr ") for ln in lines):
                table = WSPR_BANDS
            elif any("scatter" in ln.lower() for ln in lines[:3]) or any(cur_dial == f for _, f in SCATTER_BANDS):
                table = SCATTER_BANDS
            elif any(cur_dial == f for _, f in JS8_BANDS) and not any(cur_dial == f for _, f in FT8_BANDS):
                table = JS8_BANDS
            elif any(ln.startswith("ft8 ") for ln in lines):
                table = FT8_BANDS
            if table is not None:
                tgt_i = next((i for i, b in enumerate(table) if b[0].lower() == band.lower()), -1)
                if tgt_i < 0:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Band {band} not in active mode table"}
                try:
                    ans = self.link.ok(PHASED_IQ, bytes([18, tgt_i]))
                    got_hz = struct.unpack("<I", ans[:4])[0] if len(ans) >= 4 else table[tgt_i][1]
                    return {"type": "ack", "ok": True, "cmd": cmd, "band": band, "freq_hz": got_hz, "message": f"Tuned to {band} ({got_hz / 1e6:.4f} MHz)"}
                except (Exception, SystemExit):
                    pass
                cur_i = next((i for i, b in enumerate(table) if abs(b[1] - cur_dial) < 25_000), 0)
                delta = _shortest_delta(cur_i, tgt_i, len(table))
                k = "RIGHT" if delta > 0 else "LEFT"
                for _ in range(abs(delta)):
                    self.radio.press(k)
                    time.sleep(0.08)
                return {"type": "ack", "ok": True, "cmd": cmd, "band": band, "freq_hz": table[tgt_i][1], "message": f"Tuned to {band} ({table[tgt_i][1] / 1e6:.4f} MHz)"}
            return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Direct band switch not supported on screen {scr}"}

        if cmd == "cw_send":
            if not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "TX disabled (RX-only mode)."}
            raw_text = str(msg.get("text") or "").strip().upper()
            text_bytes = raw_text.encode("ascii", errors="ignore")[:48]
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"[DEMO] CW send: {raw_text or 'ABORT'}"}
            if self.flea_only and text_bytes:
                self.link.ok(PHASED_IQ, bytes([20, 0x80]))
            self.link.ok(0x38, text_bytes)
            if not text_bytes:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "CW keyer aborted."}
            return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Keying CW: {text_bytes.decode('ascii')}"}

        if cmd == "tune":
            # Exact VFO QSY in RTCW (10 Hz) or RTSSB (100 Hz)
            CW_STEPS = [10, 50, 100, 500, 1000]
            SSB_STEPS = [100, 500, 1000, 5000, 10000]
            if self.demo:
                if "freq_hz" in msg:
                    self.demo_freq_hz = max(1_800_000, min(450_000_000, round(int(msg["freq_hz"]) / 10) * 10))
                elif "delta_hz" in msg:
                    self.demo_freq_hz = max(1_800_000, min(450_000_000, round((self.demo_freq_hz + int(msg["delta_hz"])) / 10) * 10))
                return {"type": "ack", "ok": True, "cmd": cmd, "freq_hz": self.demo_freq_hz, "message": f"[DEMO] QSY → {self.demo_freq_hz / 1e6:.5f} MHz"}

            ui_now = self.radio.ui_text()
            if "rtssb " in ui_now or 'title="SSB"' in ui_now:
                # RTSSB exact QSY (100 Hz resolution via SSB_STEPS)
                def _read_ssb() -> tuple[int, int]:
                    txt = self.radio.ui_text()
                    kv_s: dict[str, str] = {}
                    for ln in txt.splitlines():
                        ln = ln.strip()
                        if ln.startswith("rtssb "):
                            kv_s.update(parse_kv_line(ln))
                    return int(kv_s.get("freq10", "0")) * 10, int(kv_s.get("step", "1000"))

                cur_f, cur_step = _read_ssb()
                if cur_f <= 0:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": "Could not read SSB VFO frequency."}
                if "freq_hz" in msg and msg["freq_hz"] is not None:
                    req_f = round(int(msg["freq_hz"]) / 100) * 100
                elif "delta_hz" in msg and msg["delta_hz"] is not None:
                    req_f = round((cur_f + int(msg["delta_hz"])) / 100) * 100
                else:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": "Missing freq_hz or delta_hz"}
                cur_bi = next((i for i, b in enumerate(SSB_BANDS) if b[2] <= cur_f <= b[3]), -1)
                tgt_bi = next((i for i, b in enumerate(SSB_BANDS) if b[2] <= req_f <= b[3]), -1)
                if tgt_bi < 0 and "delta_hz" in msg and cur_bi >= 0:
                    tgt_bi = cur_bi
                elif tgt_bi < 0:
                    lbl = band_label_hz(req_f)
                    tgt_bi = next((i for i, b in enumerate(SSB_BANDS) if b[0].lower() == lbl.lower()), -1)
                if tgt_bi < 0:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": f"{req_f / 1e6:.5f} MHz is outside supported SSB bands."}
                b_name, _, b_min, b_max = SSB_BANDS[tgt_bi]
                tgt_f = max(b_min, min(b_max, req_f))
                if cur_bi != tgt_bi:
                    n_b = len(SSB_BANDS)
                    c_i = cur_bi if cur_bi >= 0 else 6
                    fwd = (tgt_bi - c_i) % n_b
                    bwd = (c_i - tgt_bi) % n_b
                    b_delta = fwd if fwd <= bwd else -bwd
                    self.radio.press("1")
                    time.sleep(0.08)
                    k = "DOWN" if b_delta > 0 else "UP"
                    for _ in range(abs(b_delta)):
                        self.radio.press(k)
                        time.sleep(0.05)
                    self.radio.press("MENU")
                    time.sleep(0.1)
                    cur_f, cur_step = _read_ssb()
                if cur_step not in SSB_STEPS:
                    cur_step = 1000
                saved_step = cur_step

                def _set_ssb_step(want: int) -> None:
                    nonlocal cur_step
                    if cur_step == want:
                        return
                    presses = (SSB_STEPS.index(want) - SSB_STEPS.index(cur_step)) % len(SSB_STEPS)
                    for _ in range(presses):
                        self.radio.press("0")
                        time.sleep(0.045)
                    cur_step = want

                rem = tgt_f - cur_f
                if rem % cur_step == 0 and abs(rem // cur_step) <= 45:
                    if rem != 0:
                        self.radio.knob(rem // cur_step)
                else:
                    for stp in (10000, 5000, 1000, 500, 100):
                        if abs(rem) >= stp:
                            n_st = int(rem / stp)
                            if n_st != 0:
                                _set_ssb_step(stp)
                                while n_st != 0:
                                    ck = max(-45, min(45, n_st))
                                    self.radio.knob(ck)
                                    time.sleep(0.04)
                                    n_st -= ck
                                    cur_f += ck * stp
                                    rem = tgt_f - cur_f
                    _set_ssb_step(saved_step)
                time.sleep(0.05)
                actual_f, _ = _read_ssb()
                return {
                    "type": "ack",
                    "ok": True,
                    "cmd": cmd,
                    "freq_hz": actual_f or tgt_f,
                    "message": f"SSB QSY {b_name} → {(actual_f or tgt_f) / 1e6:.5f} MHz",
                }

            def _read_cw_freq() -> tuple[str, int, bool]:
                txt = self.radio.ui_text()
                for _ in range(3):
                    first_ln = next((l.strip() for l in txt.splitlines() if l.strip()), "")
                    if 'title="CW"' in first_ln or "rtcw " in txt:
                        break
                    if first_ln.startswith("screen Text "):
                        self.radio.press("BACK", long=True)
                    else:
                        self.radio.press("BACK")
                    time.sleep(0.1)
                    txt = self.radio.ui_text()
                kv_t: dict[str, str] = {}
                for ln in txt.splitlines():
                    ln = ln.strip()
                    if ln.startswith("rtcw "):
                        kv_t.update(parse_kv_line(ln))
                was_m = ('"MENU" "Edit"' in txt or '"V/M" "Func"' in txt)
                return txt, int(kv_t.get("freq10", "0")) * 10, was_m

            _, cur_f, was_mem = _read_cw_freq()
            if cur_f <= 0:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Direct QSY requires CW (RTCW) mode to be active."}

            if "freq_hz" in msg and msg["freq_hz"] is not None:
                req_f = round(int(msg["freq_hz"]) / 10) * 10
            elif "delta_hz" in msg and msg["delta_hz"] is not None:
                req_f = round((cur_f + int(msg["delta_hz"])) / 10) * 10
            else:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Missing freq_hz or delta_hz"}

            # Find target CW band containing req_f (or nearest if slightly outside edges on explicit freq_hz)
            cur_bi = next((i for i, b in enumerate(CW_BANDS) if b[2] <= cur_f <= b[3]), -1)
            tgt_bi = next((i for i, b in enumerate(CW_BANDS) if b[2] <= req_f <= b[3]), -1)
            if tgt_bi < 0 and "delta_hz" in msg and cur_bi >= 0:
                tgt_bi = cur_bi
            elif tgt_bi < 0:
                # Match by broader amateur band range and clamp to CW sub-band limits
                lbl = band_label_hz(req_f)
                tgt_bi = next((i for i, b in enumerate(CW_BANDS) if b[0].lower() == lbl.lower()), -1)
            if tgt_bi < 0:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": f"{req_f / 1e6:.5f} MHz is outside supported CW bands."}

            b_name, _, b_min, b_max = CW_BANDS[tgt_bi]
            tgt_f = max(b_min, min(b_max, req_f))

            # Switch CW band first if target is on a different band
            if cur_bi != tgt_bi:
                if was_mem:
                    self.radio.press("VM")
                    time.sleep(0.08)
                n_b = len(CW_BANDS)
                c_i = cur_bi if cur_bi >= 0 else 6
                fwd = (tgt_bi - c_i) % n_b
                bwd = (c_i - tgt_bi) % n_b
                b_delta = fwd if fwd <= bwd else -bwd
                self.radio.press("1")
                time.sleep(0.08)
                k = "DOWN" if b_delta > 0 else "UP"
                for _ in range(abs(b_delta)):
                    self.radio.press(k)
                    time.sleep(0.05)
                self.radio.press("MENU")
                time.sleep(0.1)
                if was_mem:
                    self.radio.press("VM")
                    time.sleep(0.06)
                _, cur_f, _ = _read_cw_freq()

            rem = tgt_f - cur_f
            if rem == 0:
                return {"type": "ack", "ok": True, "cmd": cmd, "freq_hz": cur_f, "message": f"Already at {cur_f / 1e6:.5f} MHz"}

            # Discover current radio tuning step once if not yet known
            if self.cw_step_hz not in CW_STEPS:
                probe_dir = 1 if cur_f < b_max else -1
                self.radio.knob(probe_dir)
                time.sleep(0.06)
                _, probe_f, _ = _read_cw_freq()
                diff = abs(probe_f - cur_f)
                if diff in CW_STEPS:
                    self.cw_step_hz = diff
                else:
                    self.cw_step_hz = 100
                cur_f = probe_f
                rem = tgt_f - cur_f

            saved_step = self.cw_step_hz or 100
            cur_step = saved_step

            def _set_step(want_step: int) -> None:
                nonlocal cur_step
                if cur_step == want_step:
                    return
                ci = CW_STEPS.index(cur_step)
                wi = CW_STEPS.index(want_step)
                presses = (wi - ci) % len(CW_STEPS)
                for _ in range(presses):
                    self.radio.press("0")
                    time.sleep(0.045)
                cur_step = want_step
                self.cw_step_hz = want_step

            def _move_with_step(step_sz: int, count: int) -> None:
                nonlocal cur_f, rem
                if count == 0:
                    return
                _set_step(step_sz)
                while count != 0:
                    chunk = max(-45, min(45, count))
                    self.radio.knob(chunk)
                    time.sleep(0.04)
                    count -= chunk
                    cur_f += chunk * step_sz
                    rem = tgt_f - cur_f

            # Fast path: if rem is an exact small multiple of current step, zero step cycling!
            if rem % cur_step == 0 and abs(rem // cur_step) <= 45:
                _move_with_step(cur_step, rem // cur_step)
            else:
                # Coarse-to-fine decomposition across [1000, 500, 100, 50, 10] Hz
                for stp in (1000, 500, 100, 50, 10):
                    if abs(rem) >= stp:
                        n_st = int(rem / stp)  # truncates toward zero
                        if n_st != 0:
                            _move_with_step(stp, n_st)
                _set_step(saved_step)

            # Final verification & 10 Hz trim if needed
            time.sleep(0.05)
            _, actual_f, _ = _read_cw_freq()
            if actual_f > 0 and actual_f != tgt_f:
                trim = tgt_f - actual_f
                if abs(trim) <= 2000:
                    for stp in (100, 50, 10):
                        if abs(trim) >= stp:
                            n_st = int(trim / stp)
                            if n_st != 0:
                                _set_step(stp)
                                self.radio.knob(max(-45, min(45, n_st)))
                                time.sleep(0.04)
                                trim -= max(-45, min(45, n_st)) * stp
                    _set_step(saved_step)
                    time.sleep(0.05)
                    _, actual_f, _ = _read_cw_freq()

            return {
                "type": "ack",
                "ok": True,
                "cmd": cmd,
                "freq_hz": actual_f or tgt_f,
                "message": f"QSY {b_name} → {(actual_f or tgt_f) / 1e6:.5f} MHz",
            }

        if cmd == "ssb_set":
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "[DEMO] Updated SSB setting"}

            def _read_ssb_kv() -> dict[str, str]:
                txt = self.radio.ui_text()
                for _ in range(2):
                    if "rtssb " in txt:
                        break
                    self.radio.press("BACK")
                    time.sleep(0.08)
                    txt = self.radio.ui_text()
                kv_s: dict[str, str] = {}
                for ln in txt.splitlines():
                    ln = ln.strip()
                    if ln.startswith("rtssb "):
                        kv_s.update(parse_kv_line(ln))
                return kv_s

            kv_s = _read_ssb_kv()
            if not kv_s:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "SSB (RTSSB) screen is not active."}

            if "sb" in msg:
                want = str(msg["sb"]).upper()
                if want in ("USB", "LSB") and kv_s.get("sb", "USB").upper() != want:
                    self.radio.press("2")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Sideband: {want}"}

            if "bw" in msg:
                tgt = max(2, min(5, int(msg["bw"])))
                cur = max(2, min(5, int(kv_s.get("bw", "4"))))
                delta = tgt - cur
                if delta != 0:
                    k = "UP" if delta > 0 else "DOWN"
                    for _ in range(abs(delta)):
                        self.radio.press(k)
                        time.sleep(0.05)
                lbl = {2: "1.2 kHz", 3: "2.2 kHz", 4: "3.0 kHz", 5: "4.0 kHz"}[tgt]
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"SSB Filter BW: {lbl}"}

            if "shift" in msg:
                tgt = max(-1000, min(1000, round(int(msg["shift"]) / 50) * 50))
                if tgt == 0:
                    self.radio.press("*")
                else:
                    cur = int(kv_s.get("shift", "0"))
                    steps = round((tgt - cur) / 50)
                    if steps != 0:
                        k = "RIGHT" if steps > 0 else "LEFT"
                        for _ in range(abs(steps)):
                            self.radio.press(k)
                            time.sleep(0.04)
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"SSB RIT / Shift: {tgt:+d} Hz"}

            if "agc" in msg:
                tgt = int(msg["agc"]) % 3
                cur = int(kv_s.get("agc", "1")) % 3
                for _ in range((tgt - cur) % 3):
                    self.radio.press("4")
                    time.sleep(0.05)
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"SSB AGC: {['FAST', 'MED', 'SLOW'][tgt]}"}

            if "nr" in msg:
                tgt = int(msg["nr"]) % 4
                cur = int(kv_s.get("nr", "0")) % 4
                for _ in range((tgt - cur) % 4):
                    self.radio.press("5")
                    time.sleep(0.05)
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"SSB Hardware NR: {['OFF', 'LOW', 'MED', 'HIGH'][tgt]}"}

            if "notch" in msg:
                want = 1 if int(msg["notch"]) else 0
                if int(kv_s.get("notch", "0")) != want:
                    self.radio.press("#")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"SSB Auto-Notch: {'AUTO' if want else 'OFF'}"}

            if "cessb" in msg:
                want = 1 if int(msg["cessb"]) else 0
                if int(kv_s.get("cessb", "1")) != want:
                    self.radio.press("3")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Speech Proc: {'CESSB+ (+2 dB)' if want else 'Linear'}"}

            if "power" in msg:
                tgt = int(msg["power"]) % 4
                cur = int(kv_s.get("pwr", "1")) % 4
                for _ in range((tgt - cur) % 4):
                    self.radio.press("6")
                    time.sleep(0.05)
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"SSB TX Power: {['Flea 0V', 'Low 1W', 'Mid 2.5W', 'High 5W'][tgt]}"}

            if "step" in msg:
                SSB_STEPS = [100, 500, 1000, 5000, 10000]
                want = int(msg["step"])
                if want not in SSB_STEPS:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Invalid SSB step: {want}"}
                cur = int(kv_s.get("step", "1000"))
                if cur not in SSB_STEPS:
                    cur = 1000
                for _ in range((SSB_STEPS.index(want) - SSB_STEPS.index(cur)) % len(SSB_STEPS)):
                    self.radio.press("0")
                    time.sleep(0.045)
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"SSB VFO Step: {want} Hz"}

            if "mic" in msg or "gate" in msg or "atten" in msg:
                # Set via RTSSB Settings menu (row 7 = Mic Gain, row 8 = Noise Gate, row 9 = RF Atten)
                self.radio.press("MENU")
                time.sleep(0.08)
                if "mic" in msg:
                    tgt = max(2, min(20, round(int(msg["mic"]) / 2) * 2))
                    cur = int(kv_s.get("mic", "10"))
                    steps = (tgt - cur) // 2
                    self.radio.knob(7)
                    time.sleep(0.05)
                    k = "RIGHT" if steps > 0 else "LEFT"
                    for _ in range(abs(steps)):
                        self.radio.press(k)
                        time.sleep(0.04)
                    self.radio.press("BACK")
                    return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Radio Mic Gain: x{tgt}"}
                if "gate" in msg:
                    tgt = max(0, min(30, round(int(msg["gate"]) / 2) * 2))
                    cur = int(kv_s.get("gate", "12"))
                    steps = (tgt - cur) // 2
                    self.radio.knob(8)
                    time.sleep(0.05)
                    k = "RIGHT" if steps > 0 else "LEFT"
                    for _ in range(abs(steps)):
                        self.radio.press(k)
                        time.sleep(0.04)
                    self.radio.press("BACK")
                    return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Noise Gate: {tgt}"}
                if "atten" in msg:
                    tgt = int(msg["atten"]) % 7
                    delta = (tgt - self.ssb_atten_idx) % 7
                    self.radio.knob(9)
                    time.sleep(0.05)
                    k = "RIGHT" if delta <= 3 else "LEFT"
                    n_st = delta if delta <= 3 else (7 - delta)
                    for _ in range(n_st):
                        self.radio.press(k)
                        time.sleep(0.045)
                    self.radio.press("BACK")
                    self.ssb_atten_idx = tgt
                    return {"type": "ack", "ok": True, "cmd": cmd, "message": f"SSB RF Atten: {'AUTO' if tgt == 0 else f'{tgt * 6} dB'}"}

            if msg.get("self_cal"):
                self.radio.press("9")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Triggered 1.5 s PA-off SSB Self-Cal"}

            return {"type": "ack", "ok": False, "cmd": cmd, "error": "Unsupported ssb_set parameters"}

        if cmd == "voice_tx_start":
            if not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Remote TX disabled (RX-only mode)."}
            freq = int(msg.get("freq_hz") or 0)
            if not (18_000_000 <= freq <= 520_000_000):
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Voice TX requires a TX-allowed band (17m–70cm, 18–520 MHz)."}
            lsb = 1 if str(msg.get("sb") or "USB").upper() == "LSB" else 0
            cessb = 1 if msg.get("cessb", True) else 0
            flea = True if self.flea_only else bool(msg.get("flea", False))
            power = 0 if flea else max(0, min(2, int(msg.get("power") or 0)))
            gate = max(0, min(30, int(msg.get("gate") or 6)))
            dur_ms = max(1000, min(60_000, int(msg.get("max_ms") or 30_000)))
            if self.demo:
                self.voice_tx_active = True
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"[DEMO] Browser Voice TX @ {freq / 1e6:.5f} MHz"}
            # Pause 18 KB/s USB RX audio stream during key-up and accept streaming 0x03 frames immediately
            self.voice_tx_accepting = True
            self.voice_tx_ring_used = 0
            self.voice_tx_bytes_sent = 0
            self.voice_tx_last_ts = time.monotonic()
            with self.voice_tx_lock:
                self.voice_tx_queue.clear()
            if self.audio_stream_active and self.fl is not None:
                try:
                    self.link.send(self.fl.AUDIO, b"\x00")
                    time.sleep(0.02)
                except (Exception, SystemExit):
                    pass
            # Clear radio ring buffer, pre-load any initial base64 chunk, then arm AUX_POLAR_MIC with USB_VOICE flag (0x40)
            self.link.ok(PHASED_IQ, bytes([13]))
            pre_b64 = msg.get("pre_ulaw_b64")
            if isinstance(pre_b64, str) and pre_b64:
                try:
                    pre = base64.b64decode(pre_b64)
                    if pre:
                        # Pre-fill up to 440 bytes (73 ms) in two 220 B packets so ring starts nicely cushioned
                        p1 = pre[:220]
                        ans = self.link.ok(PHASED_IQ, bytes([13]) + p1)
                        self.voice_tx_bytes_sent += len(p1)
                        if len(ans) >= 2:
                            self.voice_tx_ring_used = struct.unpack("<H", ans[:2])[0]
                        if len(pre) > 220:
                            p2 = pre[220:440]
                            ans2 = self.link.ok(PHASED_IQ, bytes([13]) + p2)
                            self.voice_tx_bytes_sent += len(p2)
                            if len(ans2) >= 2:
                                self.voice_tx_ring_used = struct.unpack("<H", ans2[:2])[0]
                        self.voice_tx_last_ts = time.monotonic()
                        if len(pre) > 440:
                            with self.voice_tx_lock:
                                if self.voice_tx_queue:
                                    self.voice_tx_queue[:0] = pre[440:]
                                else:
                                    self.voice_tx_queue.extend(pre[440:])
                except (Exception, SystemExit):
                    pass
            pf = (power & 3) | (0x80 if flea else 0)
            flags_lvl = (0x40 | 4) if cessb else (0xC0 | 4)  # bit 6 = USB_VOICE, bit 7 = !cessb
            blank_prof = max(0, min(2, int(msg.get("blank_prof") or 0)))
            voice_byte = (blank_prof & 3) << 6
            payload_text = bytes([lsb, 10, gate, 0, flags_lvl, 0, 0, voice_byte])
            pkt = struct.pack("<BBBIBH", 9, 6, pf, freq, 0, dur_ms & 0xFFFF) + payload_text
            self.link.ok(PHASED_IQ, pkt)
            self.voice_tx_start_ts = time.monotonic()
            self.voice_tx_last_ts = self.voice_tx_start_ts
            self.voice_tx_active = True
            sb_s = "LSB" if lsb else "USB"
            pwr_s = "Flea 0V" if flea else ["Low 1W", "Mid 2.5W", "High 5W"][power]
            return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Polar Voice TX ON ({freq / 1e6:.5f} MHz {sb_s}, {pwr_s})"}

        if cmd == "voice_tx_stop":
            self.voice_tx_active = False
            self.voice_tx_accepting = False
            with self.voice_tx_lock:
                self.voice_tx_queue.clear()
            if not self.demo:
                try:
                    self.link.send(PHASED_IQ, bytes([9, 0]))
                    time.sleep(0.06)
                except (Exception, SystemExit):
                    pass
                try:
                    self.link.ok(PHASED_IQ, bytes([13]))
                except (Exception, SystemExit):
                    pass
                if self.audio_stream_active and self.fl is not None:
                    try:
                        self.link.send(self.fl.AUDIO, bytes([self.audio_mode or 1]))
                        self.audio_renew_at = time.monotonic()
                    except (Exception, SystemExit):
                        pass
            return {"type": "ack", "ok": True, "cmd": cmd, "message": "Polar Voice TX stopped (RX resumed)."}

        if cmd == "ft8_inject":
            answer_now = bool(msg.get("answer_now"))
            if answer_now and not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "FT8 TX disabled (RX-only mode)."}
            hex_s = str(msg.get("payload_hex") or "").strip().lower()
            if len(hex_s) != 20 or not all(c in "0123456789abcdef" for c in hex_s):
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Invalid 10-byte FT8 payload."}
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "quiet": not answer_now, "message": f"[DEMO] FT8 injected {msg.get('text') or ''}".strip()}
            raw_p = bytes.fromhex(hex_s)
            par = 1 if int(msg.get("slot_parity") or 0) & 1 else 0
            flags = par | (2 if answer_now else 0)
            snr = max(-30, min(30, int(round(float(msg.get("snr") if msg.get("snr") is not None else -10)))))
            hz = max(0, min(4000, int(round(float(msg.get("hz") if msg.get("hz") is not None else 1000)))))
            pkt = struct.pack("<BBBbH", 14, 5, flags, snr, hz) + raw_p
            if self.flea_only and answer_now:
                self.link.ok(PHASED_IQ, bytes([20, 0x80]))
            self.link.ok(PHASED_IQ, pkt)
            lbl = str(msg.get("text") or "").strip()
            return {"type": "ack", "ok": True, "cmd": cmd, "quiet": not answer_now, "message": (f"FT8 Answering {lbl}" if answer_now else f"FT8+ fed {lbl}").strip()}

        if cmd in ("ft8_set", "ft8_tx"):
            if cmd == "ft8_tx" and not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "FT8 TX disabled (RX-only mode)."}
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "[DEMO] FT8 updated"}
            if cmd == "ft8_tx" and self.flea_only and not msg.get("stop"):
                self.link.ok(PHASED_IQ, bytes([20, 0x80]))
            if ("tx_hz" in msg or "hz" in msg) and not any(k in msg for k in ("answer_idx", "answer_text", "answer_call", "answer_payload_hex")):
                raw_hz = msg["tx_hz"] if "tx_hz" in msg else msg["hz"]
                hz = max(200, min(2800, round(int(raw_hz) / 50) * 50))
                ans = self.link.ok(PHASED_IQ, struct.pack("<BBH", 14, 0, hz))
                got = struct.unpack("<H", ans[:2])[0] if len(ans) >= 2 else hz
                return {"type": "ack", "ok": True, "cmd": cmd, "tx_hz": got, "message": f"FT8 TX Offset → {got} Hz"}
            if "activity" in msg:
                act = max(0, min(4, int(msg["activity"])))
                if act == 3:
                    p0 = max(1, min(32, int(msg.get("fd_n", 1))))
                    p1 = max(0, min(5, int(msg.get("fd_c", 1))))
                    p2 = max(0, min(83, int(msg.get("fd_s", 18))))
                    pkt = bytes([14, 6, act, p0, p1, p2])
                elif act == 4:
                    st = int(msg.get("ru_st", 12))
                    st = 255 if st == 255 else max(0, min(64, st))
                    ser = max(1, min(7999, int(msg.get("ru_ser", 1))))
                    ru_off = max(0, min(20, int(msg.get("ru_off", 0))))
                    pkt = struct.pack("<BBBBHB", 14, 6, act, st, ser, ru_off)
                else:
                    pkt = bytes([14, 6, act])
                ans = self.link.ok(PHASED_IQ, pkt)
                got_hz = struct.unpack("<H", ans[1:3])[0] if len(ans) >= 3 else None
                names = ["Normal", "Hound (F/H)", "NA VHF", "Field Day", "RTTY RU"]
                return {"type": "ack", "ok": True, "cmd": cmd, "activity": act, "tx_hz": got_hz, "message": f"FT8 Activity → {names[act]}"}
            if "seed_hash" in msg:
                cb = str(msg["seed_hash"] or "").strip().upper().encode("ascii", errors="ignore")[:11]
                if cb:
                    self.link.ok(PHASED_IQ, bytes([14, 7]) + cb)
                return {"type": "ack", "ok": True, "cmd": cmd, "quiet": True, "message": "Seeded hash"}
            if msg.get("dodge"):
                ans = self.link.ok(PHASED_IQ, bytes([14, 1]))
                got = struct.unpack("<H", ans[:2])[0] if len(ans) >= 2 else 900
                return {"type": "ack", "ok": True, "cmd": cmd, "tx_hz": got, "message": f"FT8 QRM Dodge → Clear TX {got} Hz"}
            if "parity" in msg:
                par = 1 if int(msg["parity"]) else 0
                self.link.ok(PHASED_IQ, bytes([14, 2, par]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"FT8 TX Cycle → {'ODD (:15/:45)' if par else 'EVEN (:00/:30)'}"}
            if msg.get("monitor"):
                self.radio.press("SIDE1")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Toggled FT8 audio monitor"}
            if msg.get("self_cal"):
                self.radio.press("8")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Triggered 1.5 s PA-off FT8 Self-Cal"}
            if msg.get("halt") or msg.get("stop"):
                self.radio.press("0")
                if isinstance(self.last_state, dict):
                    if isinstance(self.last_state.get("rad950"), dict):
                        self.last_state["rad950"]["tx"] = 0
                    if isinstance(self.last_state.get("ft8"), dict):
                        self.last_state["ft8"]["stage"] = "idle"
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "FT8 TX Halted"}
            if msg.get("cq"):
                self.radio.press("1")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "FT8 Calling CQ on next 15 s slot"}
            if "answer_idx" in msg or "answer_text" in msg or "answer_call" in msg or "answer_payload_hex" in msg:
                want_txt = str(msg.get("answer_text") or "").strip().upper()
                want_call = str(msg.get("answer_call") or "").strip().upper()
                pay_hex = str(msg.get("answer_payload_hex") or "").strip().lower()
                idx = max(0, min(7, int(msg.get("answer_idx", 0))))
                matched_lbl = ""
                found = None
                if want_txt or want_call:
                    try:
                        ui_t = self.radio.ui_text()
                        live_rows = []
                        for ln in ui_t.splitlines():
                            s_ln = ln.strip()
                            if s_ln.startswith("ft8_row "):
                                m_f = re.match(r'^ft8_row\s+(\d+)\s+(-?\d+)dB\s+(\d+)Hz\s+"([^"]*)"', s_ln)
                                if m_f:
                                    live_rows.append((int(m_f.group(1)), m_f.group(4).strip()))
                        if want_txt:
                            for r_idx, r_txt in live_rows:
                                if r_txt.upper() == want_txt:
                                    found = (r_idx, r_txt)
                                    break
                        if found is None and want_call:
                            for r_idx, r_txt in live_rows:
                                if want_call in r_txt.upper().split():
                                    found = (r_idx, r_txt)
                                    break
                        if found is not None:
                            idx, matched_lbl = found
                    except (Exception, SystemExit):
                        pass
                if found is None and len(pay_hex) == 20 and all(c in "0123456789abcdef" for c in pay_hex):
                    par = 1 if int(msg.get("slot_parity") or 0) & 1 else 0
                    snr = max(-30, min(30, int(round(float(msg.get("snr") if msg.get("snr") is not None else -10)))))
                    hz = max(0, min(4000, int(round(float(msg.get("hz") if msg.get("hz") is not None else 1000)))))
                    flags = par | 2 | (4 if msg.get("only_if_idle") else 0)
                    pkt = struct.pack("<BBBbH", 14, 5, flags, snr, hz) + bytes.fromhex(pay_hex)
                    self.link.ok(PHASED_IQ, pkt)
                    return {"type": "ack", "ok": True, "cmd": cmd, "message": f"FT8 Answering {want_txt or want_call or 'Browser FT8+ station'}"}
                if found is None and (want_txt or want_call) and "answer_idx" not in msg:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": f"{want_call or want_txt} scrolled out of radio decode buffer."}
                self.link.ok(PHASED_IQ, bytes([14, 4, idx]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"FT8 Answering {matched_lbl or f'row #{idx + 1}'}"}
            if "free_text" in msg:
                txt = str(msg["free_text"] or "").strip().upper().encode("ascii", errors="ignore")[:13]
                if not txt:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": "Enter 1–13 FT8 free-text characters."}
                self.link.ok(PHASED_IQ, bytes([14, 3]) + txt)
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"FT8 Free-Text armed: {txt.decode('ascii')}"}
            if "auto_answer" in msg:
                tgt = max(0, min(3, int(msg["auto_answer"])))
                dur_min = max(0, min(240, int(msg.get("auto_dur_min", 60))))
                self.link.ok(PHASED_IQ, struct.pack("<BBBH", 14, 8, tgt, dur_min))
                lbl = ["OFF", "New Grid", "Band+Grid", "Any Needed"][tgt]
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"FT8 Semi-Auto: {lbl}" + (f" ({dur_min}m)" if tgt else "")}
            return {"type": "ack", "ok": False, "cmd": cmd, "error": "Unsupported ft8 command"}

        if cmd == "cw_macro":
            slot = int(msg.get("slot") or 0)
            if not (1 <= slot <= 9):
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "CW macro slot must be 1..9"}
            if not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "TX disabled (RX-only mode)."}
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"[DEMO] Fired CW M{slot}"}
            ui_txt = self.radio.ui_text()
            if '"MENU" "Edit"' not in ui_txt and '"V/M" "Func"' not in ui_txt:
                self.radio.press("VM")
                time.sleep(0.08)
            self.radio.press(str(slot))
            return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Sent CW M{slot}"}

        if cmd == "cw_set":
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "[DEMO] Updated CW setting"}

            def _ensure_cw_func() -> tuple[str, dict[str, str], bool]:
                txt = self.radio.ui_text()
                # If on a CW subpage (CW SET / CW MEM / picker / Text), exit back to CW Operate first
                for _ in range(3):
                    first_ln = next((l.strip() for l in txt.splitlines() if l.strip()), "")
                    if 'title="CW"' in first_ln:
                        break
                    if first_ln.startswith("screen Text "):
                        self.radio.press("BACK", long=True)
                    else:
                        self.radio.press("BACK")
                    time.sleep(0.12)
                    txt = self.radio.ui_text()
                kv_c: dict[str, str] = {}
                for ln in txt.splitlines():
                    ln = ln.strip()
                    if ln.startswith("rtcw "):
                        kv_c.update(parse_kv_line(ln))
                was_mem = ('"MENU" "Edit"' in txt or '"V/M" "Func"' in txt)
                if was_mem:
                    self.radio.press("VM")
                    time.sleep(0.08)
                return txt, kv_c, was_mem

            # 1. Direct WPM setting (5..=45) via FUNC key 3 (PICK_WPM) + knob delta + MENU
            if "wpm" in msg or "wpm_delta" in msg:
                _, kv_c, was_mem = _ensure_cw_func()
                cur_wpm = int(kv_c.get("wpm", "20"))
                if "wpm" in msg:
                    tgt = max(5, min(45, int(msg["wpm"])))
                else:
                    tgt = max(5, min(45, cur_wpm + int(msg["wpm_delta"])))
                delta = tgt - cur_wpm
                if delta != 0:
                    self.radio.press("3")
                    time.sleep(0.08)
                    self.radio.knob(delta)
                    time.sleep(0.06)
                    self.radio.press("MENU")
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW speed set to {tgt} WPM"}

            # 2. Direct CW TX Power (0=1W, 1=2.5W, 2=5W, or 0x80/"flea"=Flea 0V)
            if "power" in msg:
                if self.flea_only or str(msg["power"]).lower() == "flea" or msg["power"] == 0x80:
                    self.link.ok(PHASED_IQ, bytes([20, 0x80]))
                    self.cw_power_cached = 0
                    return {"type": "ack", "ok": True, "cmd": cmd, "message": "CW TX power set to Flea 0V"}
                pwr = max(0, min(2, int(msg["power"])))
                _, _, was_mem = _ensure_cw_func()
                self.radio.press("MENU")   # opens CW SET at row 0
                time.sleep(0.08)
                self.radio.knob(7)         # jumps directly to row 7 (TX Power)
                time.sleep(0.06)
                if pwr == 0:
                    self.radio.press("LEFT")
                    time.sleep(0.05)
                    self.radio.press("LEFT")
                elif pwr == 2:
                    self.radio.press("RIGHT")
                    time.sleep(0.05)
                    self.radio.press("RIGHT")
                else:
                    self.radio.press("LEFT")
                    time.sleep(0.05)
                    self.radio.press("LEFT")
                    time.sleep(0.05)
                    self.radio.press("RIGHT")
                time.sleep(0.06)
                self.radio.press("BACK")
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                self.cw_power_cached = pwr
                lbl = ["LOW (1 W)", "MID (2.5 W)", "HIGH (5 W)"][pwr]
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW TX power set to {lbl}"}

            # 3. Direct Sidetone Pitch (400..=900 Hz, 50 Hz steps) via FUNC key 5 (PICK_PITCH) + knob delta + MENU
            if "pitch" in msg or "pitch_delta" in msg:
                _, kv_c, was_mem = _ensure_cw_func()
                cur_p = int(kv_c.get("pitch", "700"))
                if "pitch" in msg:
                    tgt = max(400, min(900, int(msg["pitch"])))
                else:
                    tgt = max(400, min(900, cur_p + int(msg["pitch_delta"])))
                steps = round((tgt - cur_p) / 50)
                if steps != 0:
                    self.radio.press("5")
                    time.sleep(0.08)
                    self.radio.knob(steps)
                    time.sleep(0.06)
                    self.radio.press("MENU")
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW pitch set to {cur_p + steps * 50} Hz"}

            # 4. Direct RX DSP (0=OFF, 1=NOTCH, 2=APF, 3=N+A) via CW SET row 10
            if "rxdsp" in msg:
                tgt = int(msg["rxdsp"]) % 4
                _, kv_c, was_mem = _ensure_cw_func()
                cur_d = int(kv_c.get("rxdsp", "0")) % 4
                delta = (tgt - cur_d) % 4
                if delta != 0:
                    self.radio.press("MENU")
                    time.sleep(0.08)
                    self.radio.knob(10)
                    time.sleep(0.06)
                    k = "RIGHT" if delta <= 2 else "LEFT"
                    n_steps = delta if delta <= 2 else (4 - delta)
                    for _ in range(n_steps):
                        self.radio.press(k)
                        time.sleep(0.05)
                    self.radio.press("BACK")
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                lbl = ["OFF", "NOTCH", "APF", "NOTCH+APF"][tgt]
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW RX DSP: {lbl}"}

            # 5. Direct Filter BW (0..=5 -> 500, 1.0k, 1.2k, 2.2k, 3.0k, 4.0k) via UP/DOWN on CW Operate
            if "bw" in msg:
                tgt = max(0, min(5, int(msg["bw"])))
                _, kv_c, was_mem = _ensure_cw_func()
                cur_bw = int(kv_c.get("bw500", "0"))
                delta = tgt - cur_bw
                if delta != 0:
                    k = "UP" if delta > 0 else "DOWN"
                    for _ in range(abs(delta)):
                        self.radio.press(k)
                        time.sleep(0.05)
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                lbl = ["500 Hz", "1.0 kHz", "1.2 kHz", "2.2 kHz", "3.0 kHz", "4.0 kHz"][tgt]
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW Filter BW: {lbl}"}

            # 6. Direct IF Shift (-600..=+600 Hz, 50 Hz steps) via LEFT/RIGHT on CW Operate
            if "shift" in msg or "shift_delta" in msg:
                _, _, was_mem = _ensure_cw_func()
                if "shift" in msg:
                    tgt = max(-600, min(600, round(int(msg["shift"]) / 50) * 50))
                    steps = (tgt - self.cw_shift_hz) // 50
                else:
                    steps = round(int(msg["shift_delta"]) / 50)
                    tgt = max(-600, min(600, self.cw_shift_hz + steps * 50))
                if steps != 0:
                    k = "RIGHT" if steps > 0 else "LEFT"
                    for _ in range(abs(steps)):
                        self.radio.press(k)
                        time.sleep(0.045)
                self.cw_shift_hz = tgt
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW IF Shift: {tgt:+d} Hz"}

            # 7. Direct CW AGC (0=FAST, 1=MED, 2=SLOW) via FUNC key 2 (PICK_AGC)
            if "agc" in msg:
                tgt = int(msg["agc"]) % 3
                _, _, was_mem = _ensure_cw_func()
                delta = (tgt - self.cw_agc) % 3
                if delta != 0:
                    self.radio.press("2")
                    time.sleep(0.08)
                    self.radio.knob(delta if delta == 1 else -1)
                    time.sleep(0.06)
                    self.radio.press("MENU")
                    self.cw_agc = tgt
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                lbl = ["FAST", "MED", "SLOW"][tgt]
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW AGC: {lbl}"}

            # 8. Direct Hardware NR (0=OFF, 1=LOW, 2=MED, 3=HIGH) via FUNC key 4 (PICK_NR)
            if "nr" in msg:
                tgt = int(msg["nr"]) % 4
                _, _, was_mem = _ensure_cw_func()
                delta = (tgt - self.cw_nr) % 4
                if delta != 0:
                    self.radio.press("4")
                    time.sleep(0.08)
                    self.radio.knob(delta if delta <= 2 else delta - 4)
                    time.sleep(0.06)
                    self.radio.press("MENU")
                    self.cw_nr = tgt
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                lbl = ["OFF", "LOW", "MED", "HIGH"][tgt]
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW Hardware NR: {lbl}"}

            # 9. Direct RF Attenuator (0=AUTO, 1..=6 -> 6..36 dB) via CW SET row 9
            if "atten" in msg:
                tgt = int(msg["atten"]) % 7
                _, _, was_mem = _ensure_cw_func()
                delta = (tgt - self.cw_atten_idx) % 7
                if delta != 0:
                    self.radio.press("MENU")
                    time.sleep(0.08)
                    self.radio.knob(9)
                    time.sleep(0.06)
                    k = "RIGHT" if delta <= 3 else "LEFT"
                    n_steps = delta if delta <= 3 else (7 - delta)
                    for _ in range(n_steps):
                        self.radio.press(k)
                        time.sleep(0.05)
                    self.radio.press("BACK")
                    self.cw_atten_idx = tgt
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                lbl = "AUTO" if tgt == 0 else f"{tgt * 6} dB"
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW RF Atten: {lbl}"}

            # 10. Direct VFO Step (10 / 50 / 100 / 500 / 1000 Hz) via Key 0
            if "step" in msg:
                CW_STEPS = [10, 50, 100, 500, 1000]
                want = int(msg["step"])
                if want not in CW_STEPS:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Invalid CW step: {want}"}
                _, kv_c, _ = _ensure_cw_func()
                cur_f = int(kv_c.get("freq10", "0")) * 10
                if self.cw_step_hz not in CW_STEPS and cur_f > 0:
                    # Probe current step safely with +1/-1 knob pair
                    self.radio.knob(1)
                    time.sleep(0.05)
                    _, kv_p, _ = _ensure_cw_func()
                    pf = int(kv_p.get("freq10", "0")) * 10
                    self.radio.knob(-1)
                    time.sleep(0.05)
                    diff = abs(pf - cur_f)
                    self.cw_step_hz = diff if diff in CW_STEPS else 100
                cur_s = self.cw_step_hz or 100
                presses = (CW_STEPS.index(want) - CW_STEPS.index(cur_s)) % len(CW_STEPS)
                for _ in range(presses):
                    self.radio.press("0")
                    time.sleep(0.05)
                self.cw_step_hz = want
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"VFO Step: {want} Hz"}

            # 11. Deterministic Practice Mode toggle (0=OFF, 1=ON)
            if "practice" in msg:
                want = 1 if int(msg["practice"]) else 0
                _, kv_c, was_mem = _ensure_cw_func()
                cur_p = int(kv_c.get("prac", "0"))
                if cur_p != want:
                    self.link.ok(0x38, b"")
                    time.sleep(0.04)
                    self.radio.press("*")
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW Practice: {'ON' if want else 'OFF'}"}

            # 12. Mode-safe CW FUNC actions (spot / qsy / skim / agc / abort)
            action = str(msg.get("action") or "").lower()
            if action == "abort":
                self.link.ok(0x38, b"")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "CW keyer aborted."}
            if action in ("spot", "qsy", "skim", "agc"):
                _, _, was_mem = _ensure_cw_func()
                kmap = {"skim": "7", "spot": "8", "qsy": "9", "agc": "#"}
                self.radio.press(kmap[action])
                if action == "agc":
                    self.cw_agc = (self.cw_agc + 1) % 3
                if was_mem:
                    time.sleep(0.08)
                    self.radio.press("VM")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"CW {action.upper()} triggered"}

            return {"type": "ack", "ok": False, "cmd": cmd, "error": "Unsupported cw_set parameters"}

        if cmd == "cw_mem_get":
            if self.demo:
                mems = {str(i): f"CQ DE NQ6N K ({i})" for i in range(1, 10)}
                return {"type": "ack", "ok": True, "cmd": cmd, "memories": mems, "message": "Loaded CW memories (demo)"}
            resp = self.link.ok(0x38, bytes([0x01, 0x00]))
            mems: dict[str, str] = {}
            for line in resp.decode("ascii", errors="replace").splitlines():
                if "=" in line:
                    k, v = line.split("=", 1)
                    mems[k.strip()] = v
            return {"type": "ack", "ok": True, "cmd": cmd, "memories": mems, "message": f"Loaded {len(mems)} CW memories"}

        if cmd == "cw_mem_set":
            slot = int(msg.get("slot") or 0)
            if not (1 <= slot <= 9):
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "CW memory slot must be 1..9"}
            text = str(msg.get("text") or "").encode("ascii", errors="ignore")[:32]
            if self.demo:
                val = text.decode("ascii").upper() or f"PRESET {slot}"
                return {"type": "ack", "ok": True, "cmd": cmd, "slot": slot, "text": val, "message": f"[DEMO] Saved CW M{slot}: {val}"}
            resp = self.link.ok(0x38, bytes([0x01, slot]) + text).decode("ascii", errors="replace").strip()
            saved = resp.split("=", 1)[1] if "=" in resp else text.decode("ascii")
            return {"type": "ack", "ok": True, "cmd": cmd, "slot": slot, "text": saved, "message": f"Saved CW M{slot}: {saved}"}

        if cmd == "wspr_drift":
            drift = max(-2000, min(2000, int(msg.get("drift_mhz_min") or 0)))
            if self.demo:
                self.demo_wspr_drift = drift
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"WSPR drift set to {drift:+d} mHz/min"}
            self.link.ok(PHASED_IQ, struct.pack("<Bh", 11, drift))
            return {"type": "ack", "ok": True, "cmd": cmd, "message": f"WSPR drift set to {drift:+d} mHz/min"}

        if cmd in ("wspr_set", "wspr_beacon"):
            if cmd == "wspr_beacon" and not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "WSPR TX disabled (RX-only mode)."}
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "[DEMO] WSPR updated"}
            if "tx_hz" in msg:
                hz = max(1420, min(1580, round(int(msg["tx_hz"]) / 10) * 10))
                ans = self.link.ok(PHASED_IQ, struct.pack("<BBH", 15, 0, hz))
                got = struct.unpack("<H", ans[:2])[0] if len(ans) >= 2 else hz
                return {"type": "ack", "ok": True, "cmd": cmd, "tx_hz": got, "message": f"WSPR TX Offset → {got} Hz"}
            if msg.get("dodge"):
                ans = self.link.ok(PHASED_IQ, bytes([15, 1]))
                got = struct.unpack("<H", ans[:2])[0] if len(ans) >= 2 else 1500
                return {"type": "ack", "ok": True, "cmd": cmd, "tx_hz": got, "message": f"WSPR QRM Dodge → Clear TX {got} Hz"}
            if "duty" in msg:
                dmap = {"20": 0, "20%": 0, "33": 1, "33%": 1, "50": 2, "50%": 2, "100": 3, "100%": 3}
                raw = str(msg["duty"]).strip()
                idx = dmap.get(raw, int(raw) % 4 if raw.isdigit() else 1)
                self.link.ok(PHASED_IQ, bytes([15, 2, idx]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"WSPR Duty Cycle → {['20%', '33%', '50%', '100%'][idx]}"}
            if "dbm" in msg:
                steps = WSPR_DBM_STEPS
                v = int(msg["dbm"])
                idx = steps.index(v) if v in steps else max(0, min(len(steps) - 1, v))
                self.link.ok(PHASED_IQ, bytes([15, 3, idx]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"WSPR Reported Power → {steps[idx]} dBm"}
            if "beacon" in msg:
                on = 1 if int(msg["beacon"]) else 0
                if on and not self.allow_tx and not self.flea_only:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": "WSPR TX disabled (RX-only mode)."}
                self.link.ok(PHASED_IQ, bytes([15, 4, on]))
                if not on:
                    self.wspr_tx_slot = -1
                    if isinstance(self.last_state, dict):
                        if isinstance(self.last_state.get("rad950"), dict):
                            self.last_state["rad950"]["tx"] = 0
                        if isinstance(self.last_state.get("wspr"), dict):
                            self.last_state["wspr"]["bcn"] = 0
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "WSPR Beacon ARMED" if on else "WSPR Beacon STOPPED"}
            if msg.get("monitor"):
                self.radio.press("SIDE1")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Toggled WSPR audio monitor"}
            if msg.get("self_cal"):
                self.radio.press("8")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Triggered 1.5 s PA-off WSPR Self-Cal"}
            return {"type": "ack", "ok": False, "cmd": cmd, "error": "Unsupported WSPR command"}

        if cmd in ("scatter_set", "scatter_tx"):
            if cmd == "scatter_tx" and not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Scatter TX disabled (RX-only mode)."}
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "[DEMO] Scatter updated"}
            if "sub" in msg:
                smap = {"msk144": 0, "iscat-a": 1, "iscat-b": 2, "jt4g": 3, "jt4f": 4, "jt4a": 5, "hscw": 6}
                raw = str(msg["sub"]).strip().lower()
                idx = smap.get(raw, int(raw) % 7 if raw.isdigit() else 0)
                self.link.ok(PHASED_IQ, bytes([16, 0, idx]))
                lbls = ["MSK144", "ISCAT-A", "ISCAT-B", "JT4G", "JT4F", "JT4A", "HSCW"]
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Scatter Protocol → {lbls[idx]}"}
            if "band_idx" in msg:
                idx = max(0, min(6, int(msg["band_idx"])))
                self.link.ok(PHASED_IQ, bytes([16, 1, idx]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Scatter Dial tuned (#{idx + 1})"}
            if "odd" in msg:
                odd = 1 if int(msg["odd"]) else 0
                self.link.ok(PHASED_IQ, bytes([16, 2, odd]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Scatter TX Sequence → {'ODD' if odd else 'EVEN'}"}
            if "armed" in msg:
                on = 1 if int(msg["armed"]) else 0
                if on and not self.allow_tx and not self.flea_only:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": "Scatter TX disabled (RX-only mode)."}
                if not on:
                    self.scatter_burst_until = 0.0
                self.link.ok(PHASED_IQ, bytes([16, 3, on]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Scatter UTC CQ ARMED" if on else "Scatter TX STOPPED"}
            if msg.get("monitor"):
                self.radio.press("3")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Toggled Scatter audio monitor"}
            if msg.get("self_cal"):
                self.radio.press("8")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Triggered 1.5 s HF Scatter Self-Cal"}
            if msg.get("clear"):
                self.radio.press("0")
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Cleared Scatter pings"}
            return {"type": "ack", "ok": False, "cmd": cmd, "error": "Unsupported Scatter command"}

        if cmd in ("sat_set", "sat_ptt"):
            if cmd == "sat_ptt" and not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Satellite TX disabled (RX-only mode)."}
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "[DEMO] Satellite updated"}
            if "open_pass" in msg:
                idx = max(0, min(31, int(msg["open_pass"])))
                self.link.ok(PHASED_IQ, bytes([17, 0, idx]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Tracking pass #{idx + 1}"}
            if "tp" in msg:
                idx = max(0, min(4, int(msg["tp"])))
                self.link.ok(PHASED_IQ, bytes([17, 1, idx]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Selected Transponder #{idx + 1}"}
            if "trim_hz" in msg:
                t10 = max(-3000, min(3000, round(int(msg["trim_hz"]) / 10)))
                ans = self.link.ok(PHASED_IQ, struct.pack("<BBh", 17, 2, t10))
                got = struct.unpack("<h", ans[:2])[0] * 10 if len(ans) >= 2 else t10 * 10
                return {"type": "ack", "ok": True, "cmd": cmd, "trim_hz": got, "message": f"Doppler Trim → {got:+d} Hz"}
            if "hd" in msg or "uhf_only" in msg or "power" in msg:
                flags = 0
                if "hd" in msg:
                    flags |= 0x01 | (0x10 if int(msg["hd"]) else 0)
                if "uhf_only" in msg:
                    flags |= 0x02 | (0x20 if int(msg["uhf_only"]) else 0)
                pwr = int(msg["power"]) if "power" in msg else 0xFF
                self.link.ok(PHASED_IQ, bytes([17, 3, flags, pwr & 0xFF]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Updated Satellite Doppler / TX prefs"}
            if "alarm_idx" in msg:
                idx = max(0, min(4, int(msg["alarm_idx"])))
                self.link.ok(PHASED_IQ, bytes([17, 4, idx]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Pass alarm set ({['Off', '1m', '2m', '5m', '10m'][idx]})"}
            if "min_el_idx" in msg:
                idx = max(0, min(4, int(msg["min_el_idx"])))
                self.link.ok(PHASED_IQ, bytes([17, 5, idx]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Min pass elevation → {[0, 5, 10, 15, 20][idx]}°"}
            if "ptt" in msg:
                on = 1 if int(msg["ptt"]) else 0
                if on and not self.allow_tx and not self.flea_only:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": "Satellite TX disabled (RX-only mode)."}
                self.link.ok(PHASED_IQ, bytes([17, 6, on]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "Satellite Uplink KEYED" if on else "Satellite Uplink RELEASED"}
            return {"type": "ack", "ok": False, "cmd": cmd, "error": "Unsupported Satellite command"}

        if cmd == "sat_info":
            if self.demo:
                now_u = int(time.time())
                mock = getattr(self, "_demo_sat_info", {"count": 12, "decl_deg": None, "stamp_utc": now_u - 3600, "written_utc": now_u - 3600})
                ref_u = mock.get("written_utc") or mock.get("stamp_utc") or 0
                age_h = round(max(0.0, (now_u - ref_u) / 3600.0), 1) if ref_u else None
                return {"type": "ack", "ok": True, "cmd": cmd, "sat_info": {**mock, "age_h": age_h}}
            return {"type": "ack", "ok": True, "cmd": cmd, "sat_info": self._read_sat_info_locked()}

        if cmd == "sat_sync":
            sats = msg.get("satellites") if isinstance(msg.get("satellites"), list) else []
            if not sats:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Select at least one satellite category to sync."}
            if len(sats) > 32:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Too many satellites ({len(sats)}, max 32)."}
            now_u = int(time.time())
            stamp_u = int(msg.get("fetched_utc") or now_u)
            if self.demo:
                self._demo_sat_info = {"count": len(sats), "decl_deg": None, "stamp_utc": stamp_u, "written_utc": now_u}
                return {"type": "ack", "ok": True, "cmd": cmd, "count": len(sats), "sat_info": {**self._demo_sat_info, "age_h": 0.0}, "message": f"[DEMO] Synced {len(sats)} satellites."}
            WHAT_SAT, WHAT_SAT_INFO = 12, 13
            SAT_CLEAR_IDX, SAT_NO_DECL, SAT_REC_LEN = 0xFFFF, 0x7FFF, 152
            LINK_CLOCK = 0x63
            def ask_busy(ty: int, payload: bytes, busy_s: float = 15.0) -> bytes:
                deadline = time.monotonic() + busy_s
                while True:
                    st, rest = self.link.ask(ty, payload)
                    if st == 0:
                        return rest
                    if st == 7 and time.monotonic() < deadline:
                        time.sleep(0.12)
                        continue
                    txt = rest.decode("utf-8", errors="replace").strip()
                    raise RuntimeError(f"Radio status {st}{(': ' + txt) if txt else ''} (cmd 0x{ty:02x})")
            def build_wm(what: int, idx: int, rec: bytes) -> bytes:
                return struct.pack("<BHB", what, idx & 0xFFFF, len(rec) & 0xFF) + rec
            if msg.get("sync_clock", True):
                try:
                    ask_busy(LINK_CLOCK, struct.pack("<I", now_u & 0xFFFFFFFF), busy_s=6.0)
                except Exception:
                    pass
            decl_i16 = SAT_NO_DECL
            try:
                prev = ask_busy(self.fl.READ_MANY, struct.pack("<BHH", WHAT_SAT_INFO, 0, 1), busy_s=5.0)
                if len(prev) >= 21 and prev[4] == 16:
                    decl_i16 = struct.unpack_from("<h", prev, 5)[0]
            except Exception:
                pass
            ask_busy(self.fl.BEGIN, struct.pack("<H", len(sats) + 1), busy_s=10.0)
            try:
                ask_busy(self.fl.WRITE_MANY, build_wm(WHAT_SAT, SAT_CLEAR_IDX, b""), busy_s=15.0)
                for i, s in enumerate(sats):
                    rec = base64.b64decode(str(s.get("rec_b64") or ""))
                    if len(rec) != SAT_REC_LEN:
                        raise ValueError(f"Invalid satellite record length for {s.get('name', i)}: {len(rec)}")
                    ask_busy(self.fl.WRITE_MANY, build_wm(WHAT_SAT, i, rec), busy_s=15.0)
                info16 = struct.pack("<hHII4x", decl_i16, 0, stamp_u & 0xFFFFFFFF, now_u & 0xFFFFFFFF)
                ask_busy(self.fl.WRITE_MANY, build_wm(WHAT_SAT_INFO, 0, info16), busy_s=15.0)
            finally:
                try:
                    ask_busy(self.fl.END, b"", busy_s=6.0)
                except Exception:
                    pass
            sat_info = self._read_sat_info_locked()
            return {"type": "ack", "ok": True, "cmd": cmd, "count": len(sats), "sat_info": sat_info, "message": f"Synced {len(sats)} satellites to radio."}

        if cmd == "lab_cmd":
            SUBCMD_LAB = 24
            KIND_NAMES = {0: "Idle", 1: "RfGen", 2: "Sweep", 3: "ModScope", 4: "RxDiag"}
            STATUS_NAMES = {0: "Idle", 1: "Running", 2: "Done", 3: "Error"}
            SRC_MAP = {"tone1": 0, "reg40-sine": 1, "reg40-step": 2, "cw": 3, "dual": 4, "reg30-blank": 5}
            action = str(msg.get("action") or "status").lower()
            mhz_to_f10 = lambda m: round(float(m or 0) * 100000)

            def parse_lab_summary(raw: bytes) -> dict:
                if not raw or len(raw) < 44:
                    raise RuntimeError(f"Short LabSummary ({len(raw) if raw else 0} B)")
                seq, kind, status, tx_chip, rx_chip, agc_idx, reg7d_hi, n_pts, min_idx, max_idx, mode = struct.unpack_from("<IBBBBBBBBBB", raw, 0)
                min_rssi, max_rssi, start_freq, step_10hz, a1_1f_x10, a1_3f_x10, snr_1f_db10, snr_3f_db10, thd_1f_x100, thd_3f_x100, ratio_x100, step_rise_us, step_settle_us = struct.unpack_from("<HHIIHHhhHHHHH", raw, 14)
                reg13_last = struct.unpack_from("<H", raw, 44)[0] if len(raw) >= 46 else 0
                return {
                    "seq": seq, "kind": kind, "kind_name": KIND_NAMES.get(kind, str(kind)),
                    "status": status, "status_name": STATUS_NAMES.get(status, str(status)),
                    "tx_chip": tx_chip, "rx_chip": rx_chip, "agc_idx": agc_idx, "reg7d_hi": reg7d_hi,
                    "n_pts": n_pts, "min_idx": min_idx, "max_idx": max_idx, "mode": mode,
                    "min_dbm": min_rssi / 2.0 - 160.0, "max_dbm": max_rssi / 2.0 - 160.0,
                    "start_freq": start_freq, "step_10hz": step_10hz,
                    "a1_1f": a1_1f_x10 / 10.0, "a1_3f": a1_3f_x10 / 10.0,
                    "snr_1f_db": snr_1f_db10 / 10.0, "snr_3f_db": snr_3f_db10 / 10.0,
                    "thd_1f_pct": None if thd_1f_x100 == 0xFFFF else thd_1f_x100 / 100.0,
                    "thd_3f_pct": None if thd_3f_x100 == 0xFFFF else thd_3f_x100 / 100.0,
                    "ratio": ratio_x100 / 100.0,
                    "step_rise_us": step_rise_us, "step_settle_us": step_settle_us, "reg13_last": reg13_last,
                }

            def get_lab_status() -> dict:
                return parse_lab_summary(self.link.ok(PHASED_IQ, bytes([SUBCMD_LAB, 0])))

            def wait_lab_done(prev_seq: int, timeout_s: float = 10.0) -> dict:
                deadline = time.monotonic() + timeout_s
                while time.monotonic() < deadline:
                    s = get_lab_status()
                    if s["seq"] != prev_seq and s["status"] in (2, 3):
                        return s
                    time.sleep(0.055)
                raise TimeoutError(f"Hiram Lab timed out waiting for seq > {prev_seq}")

            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "action": action, "demo": True, "summary": {"seq": 1, "kind": 0, "kind_name": "Idle", "status": 0, "status_name": "Idle"}, "message": "[DEMO] Hiram Lab"}

            if action == "status":
                summary = get_lab_status()
                return {"type": "ack", "ok": True, "cmd": cmd, "action": action, "summary": summary, "message": f"Lab {summary['kind_name']}: {summary['status_name']}"}

            if action == "stop":
                prev = get_lab_status()["seq"]
                self.link.ok(PHASED_IQ, bytes([SUBCMD_LAB, 6]))
                deadline = time.monotonic() + 3.0
                summary = get_lab_status()
                while time.monotonic() < deadline and not (summary["seq"] != prev and summary["status"] == 0):
                    time.sleep(0.05)
                    summary = get_lab_status()
                return {"type": "ack", "ok": True, "cmd": cmd, "action": action, "summary": summary, "message": "Hiram Lab stopped (DAC2 = 0 V)"}

            if action == "gen":
                prev = get_lab_status()["seq"]
                src_key = str(msg.get("mode") or "cw").lower()
                src_code = SRC_MAP.get(src_key, 3)
                f1 = mhz_to_f10(msg.get("freq_mhz") or 144.2)
                f2 = mhz_to_f10(msg.get("freq2_mhz")) if msg.get("freq2_mhz") else 0
                mod_hz = max(0, min(65535, int(msg.get("mod_hz", 1000))))
                dev = max(0, min(255, int(msg.get("dev", 25))))
                tx_chip = int(msg["tx_chip"]) if msg.get("tx_chip") in (0, 1) else 0xFF
                pkt = struct.pack("<BBBBIIHHH", SUBCMD_LAB, 1, tx_chip, src_code, f1, f2, mod_hz, dev, 0x0057)
                self.link.ok(PHASED_IQ, pkt)
                summary = wait_lab_done(prev, 3.5)
                return {"type": "ack", "ok": summary["status"] == 2, "cmd": cmd, "action": action, "summary": summary, "message": f"Flea RF Gen {src_key.upper()} @ {float(msg.get('freq_mhz') or 144.2):.3f} MHz (0 V PA)"}

            if action in ("sweep", "scope", "rxdiag"):
                paused_audio = False
                if self.audio_stream_active and self.fl is not None:
                    try:
                        self.link.ok(self.fl.AUDIO, b"\x00")
                        paused_audio = True
                        time.sleep(0.03)
                    except (Exception, SystemExit):
                        pass
                try:
                    if action == "sweep":
                        prev = get_lab_status()["seq"]
                        start_f10 = mhz_to_f10(msg.get("start_mhz") or 425.0)
                        step_f10 = max(100, mhz_to_f10(msg.get("step_mhz") or 0.5))
                        count = max(2, min(64, int(msg.get("count") or 49)))
                        tx_chip = 0 if msg.get("tx_chip") == 0 else 1
                        agc = max(0, min(5, int(msg.get("agc", 3))))
                        harm = max(0, min(2, int(msg.get("harm", 1))))
                        pkt = struct.pack("<BBBBBBBIIH", SUBCMD_LAB, 2, tx_chip, harm & 0x7F, agc, 0xFF, count, start_f10, step_f10, 0x0057)
                        self.link.ok(PHASED_IQ, pkt)
                        summary = wait_lab_done(prev, 12.0)
                        points = []
                        idx = 0
                        while idx < summary["n_pts"]:
                            chunk = min(32, summary["n_pts"] - idx)
                            raw = self.link.ok(PHASED_IQ, bytes([SUBCMD_LAB, 4, idx, chunk]))
                            n = len(raw) // 6
                            for j in range(n):
                                f1, h2, r13 = struct.unpack_from("<HHH", raw, j * 6)
                                f_mhz = (start_f10 + (idx + j) * step_f10) / 100000.0
                                points.append({
                                    "idx": idx + j, "freq_mhz": round(f_mhz, 4),
                                    "f1_dbm": f1 / 2.0 - 160.0,
                                    "h2_dbm": (h2 / 2.0 - 160.0) if h2 > 0 else None,
                                    "reg13": r13,
                                })
                            idx += chunk
                        return {"type": "ack", "ok": summary["status"] == 2, "cmd": cmd, "action": action, "summary": summary, "points": points, "message": f"Sweep complete ({len(points)} pts, AGC {agc})"}

                    if action == "scope":
                        prev = get_lab_status()["seq"]
                        src_key = str(msg.get("src") or "reg40-sine").lower()
                        src_code = SRC_MAP.get(src_key, 1)
                        exp = int(msg.get("exp", 8))
                        exp_flag = 1 if exp == 7 else (2 if exp == 6 else 0)
                        count_byte = exp_flag & 0x03
                        if msg.get("fs12k"):
                            count_byte |= 0x80
                        if msg.get("upd12k"):
                            count_byte |= 0xC0
                        fs_hz = 12000 if (msg.get("fs12k") or msg.get("upd12k")) else 6000
                        f10 = mhz_to_f10(msg.get("freq_mhz") or 144.2)
                        mod_hz = max(50, min(4000, int(msg.get("mod_hz", 500))))
                        dev = max(1, min(127, int(msg.get("dev", 32))))
                        agc = max(0, min(5, int(msg.get("agc", 3))))
                        tx_chip = 1 if msg.get("tx_chip") == 1 else 0
                        pkt = struct.pack("<BBBBBBBIHHH", SUBCMD_LAB, 3, tx_chip, src_code, agc, 0xFF, count_byte, f10, mod_hz, dev, 0x0057)
                        self.link.ok(PHASED_IQ, pkt)
                        summary = wait_lab_done(prev, 7.0)

                        def read_pcm(pass_idx: int) -> list:
                            out = []
                            idx = 0
                            while idx < 128:
                                chunk = min(64, 128 - idx)
                                raw = self.link.ok(PHASED_IQ, bytes([SUBCMD_LAB, 5, pass_idx, idx, chunk]))
                                n = len(raw) // 2
                                out.extend(struct.unpack_from(f"<{n}h", raw, 0))
                                idx += chunk
                            return out

                        pcm_1f = read_pcm(0)
                        pcm_3f = read_pcm(1)
                        return {"type": "ack", "ok": summary["status"] == 2, "cmd": cmd, "action": action, "summary": summary, "pcm_1f": pcm_1f, "pcm_3f": pcm_3f, "fs_hz": fs_hz, "message": f"3x Phase Scope done (ratio {summary['ratio']:.2f}x)"}

                    if action == "rxdiag":
                        prev = get_lab_status()["seq"]
                        f10 = mhz_to_f10(msg.get("freq_mhz") or 144.2)
                        tx_chip = 1 if msg.get("tx_chip") == 1 else 0
                        pkt = struct.pack("<BBBIH", SUBCMD_LAB, 7, tx_chip, f10, 0x0057)
                        self.link.ok(PHASED_IQ, pkt)
                        summary = wait_lab_done(prev, 7.0)
                        raw = self.link.ok(PHASED_IQ, bytes([SUBCMD_LAB, 4, 0, 10]))
                        rows = []
                        for i in range(len(raw) // 6):
                            rssi, rms10, r13 = struct.unpack_from("<HHH", raw, i * 6)
                            rows.append({
                                "agc": (i % 5) + 1, "reg7d_hi": "0xE9" if i < 5 else "0x00",
                                "rssi_dbm": rssi / 2.0 - 160.0, "pa2_rms": rms10 / 10.0, "reg13": r13,
                            })
                        return {"type": "ack", "ok": summary["status"] == 2, "cmd": cmd, "action": action, "summary": summary, "rows": rows, "message": f"RX Gain & REG_7D diag complete ({len(rows)} rows)"}
                finally:
                    if paused_audio and self.audio_stream_active and self.fl is not None:
                        try:
                            self.link.send(self.fl.AUDIO, bytes([self.audio_mode or 2]))
                            self.audio_renew_at = time.monotonic()
                        except (Exception, SystemExit):
                            pass

            return {"type": "ack", "ok": False, "cmd": cmd, "action": action, "error": f"Unknown Lab action: {action}"}

        if cmd == "clock_sync":
            action = str(msg.get("action") or "usb_now").lower()
            if action == "auto_usb":
                self.auto_usb_clock = bool(msg.get("enabled", True))
                if self.auto_usb_clock and not self.demo:
                    res = self.sync_clock_usb_locked(align_second=True)
                    ts = time.strftime("%H:%M:%SZ", time.gmtime(res["utc"]))
                    return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Auto USB/NTP UTC enabled · synced {ts}"}
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Auto USB/NTP UTC {'enabled' if self.auto_usb_clock else 'paused'}"}
            if action == "usb_now":
                self.auto_usb_clock = True
                res = self.sync_clock_usb_locked(align_second=True)
                ts = time.strftime("%H:%M:%SZ", time.gmtime(res["utc"]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"UTC synced via USB NTP ({ts}, {res['edge_ms']:+d} ms)"}
            return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Unknown clock_sync action: {action}"}

        if cmd == "wwv_sync":
            action = str(msg.get("action") or "start").lower()
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": f"[DEMO] WWV sync {action}"}
            if action == "stop":
                self.link.ok(PHASED_IQ, bytes([19, 0]))
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "WWV/CHU sync stopped — returned to operating dial"}
            if action == "freq_cal":
                ans = self.link.ok(PHASED_IQ, bytes([19, 2]))
                if len(ans) >= 2 and ans[0]:
                    ppm = struct.unpack("b", ans[1:2])[0]
                    return {"type": "ack", "ok": True, "cmd": cmd, "message": f"WWV Freq Cal saved ({ppm:+d} ppm)"}
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "WWV AM carrier not locked yet — wait a few seconds"}
            preset = max(0, min(len(WWV_PRESET_NAMES) - 1, int(msg.get("preset", 0))))
            try:
                self.link.ok(PHASED_IQ, bytes([19, 1, preset]))
            except Exception:
                # If not currently inside a Rad950 host mode, open FT8 first so Rad950Host is attached
                self._execute_cmd_locked({"cmd": "switch_mode", "mode": "ft8"})
                time.sleep(0.35)
                self.link.ok(PHASED_IQ, bytes([19, 1, preset]))
            return {"type": "ack", "ok": True, "cmd": cmd, "message": f"Listening on {WWV_PRESET_NAMES[preset]} for :00 minute marker…"}

        if cmd == "ota_sync":
            self.auto_usb_clock = False
            self.last_usb_clock_sync = 0.0
            if not self.demo:
                self.link.ok(PHASED_IQ, bytes([19, 3]))
            return {"type": "ack", "ok": True, "cmd": cmd, "message": "OTA channel-listening slot sync active (sweeping for peer boundary…)"}

        if cmd == "hf_prealign":
            freq = int(msg.get("freq") or 0)
            if not (18_000_000 <= freq <= 30_000_000):
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "HF Pre-Align freq must be 18–30 MHz"}
            if not self.demo:
                self.link.ok(PHASED_IQ, struct.pack("<BI", 10, freq))
            return {"type": "ack", "ok": True, "cmd": cmd, "message": f"HF Pre-Align pulse at {freq / 1e6:.6f} MHz"}

        if cmd == "aux_tune":
            mode_name = str(msg.get("mode") or "rtty").lower()
            ui_map = {"ft4": 0, "bpsk31": 1, "fmhell": 2, "rtty": 3, "qrss": 4, "polar-ssb": 5, "polar-mic": 5}
            mode_ui = ui_map.get(mode_name, 3)
            freq = int(msg.get("freq") or 0)
            if not (1_800_000 <= freq <= 520_000_000):
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "RX frequency must be 1.8–520 MHz"}
            if self.demo:
                self.demo_freq_hz = freq
                return {"type": "ack", "ok": True, "cmd": cmd, "freq": freq, "message": f"[DEMO] Digital QSO RX → {freq / 1e6:.6f} MHz"}
            self.link.ok(PHASED_IQ, struct.pack("<BBI", 25, mode_ui, freq))
            return {"type": "ack", "ok": True, "cmd": cmd, "freq": freq, "message": f"Digital QSO RX → {freq / 1e6:.6f} MHz"}

        if cmd == "aux_tx":
            if not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Remote TX disabled. Restart CLI with --flea-only or --allow-tx."}
            mode_name = str(msg.get("mode") or "").lower()
            if mode_name not in AUX_MODES:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Unknown aux mode: {mode_name}"}
            freq = int(msg.get("freq") or 0)
            if not (18_000_000 <= freq <= 520_000_000):
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "TX frequency must be 18–520 MHz"}
            flea = True if self.flea_only else bool(msg.get("flea", True))
            power = 0 if flea else max(0, min(2, int(msg.get("power") or 0)))
            text = str(msg.get("text") or "").encode("ascii", errors="ignore")[:48]
            param = int(msg.get("param") or 0)
            profile = int(msg.get("profile") or 0)
            if AUX_MODES[mode_name] == 5:
                if not 0 <= param <= 65535 or not 0 <= profile <= 2:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": "Invalid polar test duration or profile"}
            else:
                param = max(0, min(255, param))
            if self.demo:
                self.demo_freq_hz = freq
                return {
                    "type": "ack",
                    "ok": True,
                    "cmd": cmd,
                    "message": f"[DEMO] TX {mode_name.upper()} @ {freq / 1e6:.6f} MHz ({'Flea 0V' if flea else f'Pwr {power}'})",
                }
            mode_id = AUX_MODES[mode_name]
            pf = (power & 3) | (0x80 if flea else 0)
            m0 = 0 if mode_id in (5, 6) else (100 if mode_id == 0 else (5 if mode_id == 3 else (30 if mode_id == 7 else (20 if mode_id in (8, 9) else 10))))
            # Match firmware USB dial -> RF carrier offsets (`crates/ferrite-app/src/rad950.rs`)
            # Allow browser RTTY/digital waterfall click-to-netting via explicit `audio_hz`!
            if msg.get("audio_hz") is not None and mode_id not in (5, 6):
                offset_hz = max(150, min(3500, int(msg.get("audio_hz"))))
            else:
                offset_hz = {
                    "polar-ssb": 0, "polar-mic": 0,
                    "polar_ssb": 0, "polar_mic": 0,
                    "iscat-a": 1012, "iscat-b": 560,
                    "jt4g": 798, "jt4f": 1034, "jt4a": 1264,
                    "hscw": 800,
                }.get(mode_name, 1000)
            tx_rf_hz = freq + offset_hz
            if mode_id == 6:
                payload_text = bytes([0, 10, 10, 0, 4])
                param_u16 = param or 60_000
            elif mode_id == 5:
                # Require the 6 kHz firmware before using its automatic center.
                _, status, _ = struct.unpack("<BBH", self.link.ok(PHASED_IQ, bytes([23])))
                if status & 0x40:
                    return {"type": "ack", "ok": False, "cmd": cmd, "error": "Polar test already running"}
                payload_text = bytes([profile])
                param_u16 = param or 4_000
            elif mode_name == "iscat-b":
                payload_text = text
                param_u16 = 0x8000 | (param or 600)
            elif mode_name == "iscat-a":
                payload_text = text
                param_u16 = param or 300
            elif mode_name == "jt4g":
                payload_text = text
                param_u16 = 2
            elif mode_name == "jt4f":
                payload_text = text
                param_u16 = 1
            elif mode_name == "jt4a":
                payload_text = text
                param_u16 = 0
            else:
                payload_text = text
                param_u16 = param
            pkt = struct.pack("<BBBIBH", 9, mode_id, pf, tx_rf_hz, m0 & 0xFF, param_u16 & 0xFFFF) + payload_text
            self.link.ok(PHASED_IQ, pkt)
            if not flea and mode_id in (7, 8, 9, 10):
                self.scatter_burst_until = time.monotonic() + (47.6 if mode_id == 9 else 14.35)
            return {
                "type": "ack",
                "ok": True,
                "cmd": cmd,
                "message": f"TX {mode_name.upper()} @ {freq / 1e6:.6f} MHz ({'Flea 0V' if flea else f'Pwr {power}'})",
            }

        if cmd == "lpm_off":
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "[DEMO] Low Power Mode turned Off."}
            rec = bytearray(self.link.read(self.fl.SETTINGS, 0))
            if len(rec) <= 306:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Unexpected settings record size ({len(rec)} B)."}
            rec[306] = 0
            self.link.write(self.fl.SETTINGS, 0, bytes(rec))
            return {"type": "ack", "ok": True, "cmd": cmd, "message": "Low Power Mode set to Off (HF RX restored)."}

        if cmd in ("radio_settings_get", "radio_settings_set"):
            if self.link is None or getattr(self.link.p, "ser", None) is None:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "USB link reconnecting — retry in a moment."}
            # Verified binary offsets in Ferrite/Hiram Settings record (asserted in tests::lpm::settings_lpm_offset_stable)
            def _latlon_to_grid(lat: float, lon: float) -> str:
                lo = max(0.0, min(359.9999, lon + 180.0))
                la = max(0.0, min(179.9999, lat + 90.0))
                f_lo = int(lo // 20.0)
                f_la = int(la // 10.0)
                s_lo = int((lo % 20.0) // 2.0)
                s_la = int((la % 10.0) // 1.0)
                sub_lo = int(((lo % 2.0) / 2.0) * 24.0)
                sub_la = int(((la % 1.0) / 1.0) * 24.0)
                return f"{chr(65 + f_lo)}{chr(65 + f_la)}{s_lo}{s_la}{chr(97 + sub_lo)}{chr(97 + sub_la)}"

            def _grid_to_latlon(g: str) -> tuple[float, float] | None:
                s = g.strip().upper()
                if not re.match(r"^[A-R]{2}[0-9]{2}([A-X]{2})?$", s):
                    return None
                lon = (ord(s[0]) - 65) * 20.0 - 180.0 + int(s[2]) * 2.0
                lat = (ord(s[1]) - 65) * 10.0 - 90.0 + int(s[3]) * 1.0
                if len(s) == 6:
                    lon += (ord(s[4]) - 65) * (2.0 / 24.0) + (1.0 / 24.0)
                    lat += (ord(s[5]) - 65) * (1.0 / 24.0) + (0.5 / 24.0)
                else:
                    lon += 1.0
                    lat += 0.5
                return lat, lon

            def _decode_settings(buf: bytes) -> dict[str, Any]:
                cs_raw = bytes(buf[0:10]).split(b"\x00", 1)[0]
                cs = cs_raw.decode("ascii", errors="ignore").strip().upper()
                fixed_on = bool(buf[253])
                lat_1e7, lon_1e7 = struct.unpack_from("<ii", buf, 254)
                lat_d = round(lat_1e7 / 1e7, 5)
                lon_d = round(lon_1e7 / 1e7, 5)
                grid_s = _latlon_to_grid(lat_d, lon_d) if fixed_on and (lat_1e7 != 0 or lon_1e7 != 0) else ""
                return {
                    "callsign": cs,
                    "fixed_on": fixed_on,
                    "grid": grid_s,
                    "fixed_lat": lat_d if fixed_on else None,
                    "fixed_lon": lon_d if fixed_on else None,
                    "tz": int(buf[74]),
                    "clock": int(buf[75]),
                    "clock_gps": bool(buf[76]),
                    "units": int(buf[77]),
                    "bt": bool(buf[89]),
                    "lpm": int(buf[306]),
                    "backlight": int(buf[338]),
                    "gps": int(buf[372]),
                    "key_beep": bool(buf[386]),
                    "alert_tones": bool(buf[388]),
                    "brightness": int(buf[393]),
                }

            if self.demo:
                demo_st = {
                    "callsign": self.args.call or "NQ6N",
                    "fixed_on": bool(self.args.grid),
                    "grid": self.args.grid or "EN51",
                    "tz": 14, "clock": 0, "clock_gps": True, "units": 0,
                    "bt": True, "lpm": 0, "backlight": 5, "gps": 2,
                    "key_beep": True, "alert_tones": True, "brightness": 10,
                }
                return {"type": "ack", "ok": True, "cmd": cmd, "settings": demo_st, "message": "[DEMO] Radio settings synced."}

            rec = bytearray(self.link.read(self.fl.SETTINGS, 0))
            if len(rec) <= 393:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Unexpected settings record size ({len(rec)} B)."}

            if cmd == "radio_settings_get":
                dec = _decode_settings(rec)
                if dec["callsign"]:
                    self.radio_call = dec["callsign"]
                return {"type": "ack", "ok": True, "cmd": cmd, "settings": dec}

            # radio_settings_set: patch only supplied fields, leaving protected & unrelated fields untouched
            patch = msg.get("settings") if isinstance(msg.get("settings"), dict) else msg
            if "callsign" in patch and patch["callsign"] is not None:
                cs_clean = re.sub(r"[^A-Z0-9/\-]", "", str(patch["callsign"]).strip().upper())[:10]
                cs_bytes = cs_clean.encode("ascii").ljust(10, b"\x00")
                rec[0:10] = cs_bytes
            if "grid" in patch and patch["grid"] is not None:
                g_str = str(patch["grid"]).strip()
                if not g_str:
                    rec[253] = 0
                else:
                    ll = _grid_to_latlon(g_str)
                    if ll is None:
                        return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Invalid Maidenhead grid square: {g_str!r} (expected e.g. EN51 or EN51tr)."}
                    rec[253] = 1
                    struct.pack_into("<ii", rec, 254, int(round(ll[0] * 1e7)), int(round(ll[1] * 1e7)))
            elif "fixed_on" in patch:
                rec[253] = 1 if patch["fixed_on"] else 0
            if "tz" in patch and patch["tz"] is not None:
                rec[74] = max(0, min(37, int(patch["tz"])))
            if "clock" in patch and patch["clock"] is not None:
                rec[75] = 1 if int(patch["clock"]) else 0
            if "clock_gps" in patch and patch["clock_gps"] is not None:
                rec[76] = 1 if patch["clock_gps"] else 0
            if "units" in patch and patch["units"] is not None:
                rec[77] = max(0, min(2, int(patch["units"])))
            if "bt" in patch and patch["bt"] is not None:
                rec[89] = 1 if patch["bt"] else 0
            if "lpm" in patch and patch["lpm"] is not None:
                rec[306] = max(0, min(2, int(patch["lpm"])))
            if "backlight" in patch and patch["backlight"] is not None:
                rec[338] = max(0, min(8, int(patch["backlight"])))
            if "gps" in patch and patch["gps"] is not None:
                rec[372] = max(0, min(2, int(patch["gps"])))
            if "key_beep" in patch and patch["key_beep"] is not None:
                rec[386] = 1 if patch["key_beep"] else 0
            if "alert_tones" in patch and patch["alert_tones"] is not None:
                rec[388] = 1 if patch["alert_tones"] else 0
            if "brightness" in patch and patch["brightness"] is not None:
                rec[393] = max(1, min(10, int(patch["brightness"])))

            self.link.write(self.fl.SETTINGS, 0, bytes(rec))
            # Read back sanitized record from radio to confirm exact stored state
            verify = self.link.read(self.fl.SETTINGS, 0)
            dec = _decode_settings(verify if len(verify) > 393 else rec)
            if dec["callsign"]:
                self.radio_call = dec["callsign"]
                self.spots.set_identity(call=dec["callsign"])
            if dec["grid"]:
                self.args.grid = dec["grid"][:6]
                self.spots.set_identity(grid=dec["grid"][:6])
            return {"type": "ack", "ok": True, "cmd": cmd, "settings": dec, "message": "Radio settings saved to flash."}

        if cmd in ("aprs_get", "aprs_refresh", "aprs_watch"):
            if cmd == "aprs_watch":
                self.aprs_watch = bool(msg.get("enabled", True))
            snap = self.poll_aprs_snapshot_locked()
            return {"type": "ack", "ok": True, "cmd": cmd, "aprs": snap}

        if cmd == "aprs_beacon":
            if not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "TX disabled (RX-only mode)."}
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "message": "[DEMO] APRS position beacon sent."}
            self.link.ok(self.fl.BEACON, b"")
            return {"type": "ack", "ok": True, "cmd": cmd, "message": "APRS beacon queued on radio."}

        if cmd == "aprs_msg_send":
            if not self.allow_tx and not self.flea_only:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "TX disabled (RX-only mode)."}
            to = re.sub(r"[^A-Z0-9\-]", "", str(msg.get("to") or "").strip().upper())[:9]
            body = "".join(ch for ch in str(msg.get("text") or "").strip() if 32 <= ord(ch) <= 126 and ch not in "|~{")[:67]
            if not to:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Destination callsign required (1-9 chars A-Z, 0-9, -)."}
            if not body:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Message text required (1-67 printable chars, no | ~ {)."}
            if self.demo:
                self._demo_aprs["msgs"].insert(0, {"in": False, "peer": to, "text": body, "ago_s": 0, "state": "acked", "state_code": 3, "tries": 1})
                snap = self.poll_aprs_snapshot_locked()
                return {"type": "ack", "ok": True, "cmd": cmd, "queued_live": True, "aprs": snap, "message": f"[DEMO] Sent APRS message to {to}."}
            to_b, body_b = to.encode("ascii"), body.encode("ascii")
            r = self.link.ok(self.fl.MSG_SEND, bytes([len(to_b)]) + to_b + bytes([len(body_b)]) + body_b)
            live_now = bool(r and r[0])
            snap = self.poll_aprs_snapshot_locked()
            note = "Transmitting now (APRS mode on)." if live_now else "Queued (enable APRS mode to transmit)."
            return {"type": "ack", "ok": True, "cmd": cmd, "queued_live": live_now, "aprs": snap, "message": f"Message to {to}: {note}"}

        if cmd == "aprs_msg_stop":
            to = str(msg.get("to") or "").strip().upper()
            body = str(msg.get("text") or "")
            if not to or not body:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Missing to/text for aprs_msg_stop."}
            if self.demo:
                for m_item in self._demo_aprs["msgs"]:
                    if not m_item["in"] and m_item["peer"].upper() == to and m_item["text"] == body:
                        m_item["state"] = "cancelled"
                        m_item["state_code"] = 7
                        break
                snap = self.poll_aprs_snapshot_locked()
                return {"type": "ack", "ok": True, "cmd": cmd, "aprs": snap, "message": f"[DEMO] Stopped retrying message to {to}."}
            to_b, body_b = to.encode("ascii"), body.encode("ascii")
            self.link.ok(self.fl.MSG_STOP, bytes([len(to_b)]) + to_b + bytes([len(body_b)]) + body_b)
            snap = self.poll_aprs_snapshot_locked()
            return {"type": "ack", "ok": True, "cmd": cmd, "aprs": snap, "message": f"Stopped retrying message to {to}."}

        if cmd == "aprs_msg_delete":
            inbound = bool(msg.get("inbound") or msg.get("in"))
            peer = str(msg.get("peer") or "").strip().upper()
            body = str(msg.get("text") or "")
            if not peer or not body:
                return {"type": "ack", "ok": False, "cmd": cmd, "error": "Missing peer/text for aprs_msg_delete."}
            if self.demo:
                for i, m_item in enumerate(self._demo_aprs["msgs"]):
                    if bool(m_item["in"]) == inbound and m_item["peer"].upper() == peer and m_item["text"] == body:
                        self._demo_aprs["msgs"].pop(i)
                        break
                snap = self.poll_aprs_snapshot_locked()
                return {"type": "ack", "ok": True, "cmd": cmd, "aprs": snap, "message": "Deleted APRS message."}
            p_b, b_b = peer.encode("ascii"), body.encode("ascii")
            self.link.ok(self.fl.MSG_DELETE, bytes([1 if inbound else 0, len(p_b)]) + p_b + bytes([len(b_b)]) + b_b)
            snap = self.poll_aprs_snapshot_locked()
            return {"type": "ack", "ok": True, "cmd": cmd, "aprs": snap, "message": "Deleted APRS message."}

        if cmd == "aprs_msg_read":
            peer = str(msg.get("peer") or "").strip().upper()[:9]
            if self.demo:
                cnt = 0
                for m_item in self._demo_aprs["msgs"]:
                    if m_item["in"] and m_item["state"] == "unread" and (not peer or m_item["peer"].upper() == peer):
                        m_item["state"] = "read"
                        m_item["state_code"] = 1
                        cnt += 1
                snap = self.poll_aprs_snapshot_locked()
                return {"type": "ack", "ok": True, "cmd": cmd, "count": cnt, "aprs": snap, "message": f"Marked {cnt} message(s) read."}
            p_b = peer.encode("ascii")
            r = self.link.ok(self.fl.MSG_READ, bytes([len(p_b)]) + p_b)
            cnt = int(r[0]) if r else 0
            snap = self.poll_aprs_snapshot_locked()
            return {"type": "ack", "ok": True, "cmd": cmd, "count": cnt, "aprs": snap, "message": f"Marked {cnt} message(s) read."}

        if cmd == "aprs_cfg_set":
            if self.demo:
                if "aprs_mode" in msg:
                    self._demo_aprs["aprs_mode"] = bool(msg["aprs_mode"])
                    if self._demo_aprs["aprs_mode"]:
                        self._demo_aprs["tracker"] = False
                if "tracker" in msg:
                    self._demo_aprs["tracker"] = bool(msg["tracker"])
                    if self._demo_aprs["tracker"]:
                        self._demo_aprs["aprs_mode"] = False
                if "aprs_mute" in msg:
                    self._demo_aprs["aprs_mute"] = bool(msg["aprs_mute"])
                if "aprs_fixed" in msg:
                    self._demo_aprs["aprs_fixed"] = bool(msg["aprs_fixed"])
                if isinstance(msg.get("cfg"), dict):
                    self._demo_aprs["cfg"].update(msg["cfg"])
                    fm = float(self._demo_aprs["cfg"].get("freq_mhz") or 0)
                    self._demo_aprs["effective_freq_mhz"] = fm if fm > 0 else self._demo_aprs["region_freq_mhz"]
                snap = self.poll_aprs_snapshot_locked()
                return {"type": "ack", "ok": True, "cmd": cmd, "aprs": snap, "message": "[DEMO] APRS settings saved."}
            if any(k in msg for k in ("aprs_mode", "tracker", "aprs_mute", "aprs_fixed")):
                s_rec = bytearray(self.link.read(self.fl.SETTINGS, 0))
                if len(s_rec) > SETTINGS_TRACKER_OFFSET:
                    if "aprs_mode" in msg and msg["aprs_mode"] is not None:
                        on = bool(msg["aprs_mode"])
                        s_rec[SETTINGS_APRS_MODE_OFFSET] = 1 if on else 0
                        if on:
                            s_rec[SETTINGS_TRACKER_OFFSET] = 0
                    if "tracker" in msg and msg["tracker"] is not None:
                        tr = bool(msg["tracker"])
                        s_rec[SETTINGS_TRACKER_OFFSET] = 1 if tr else 0
                        if tr:
                            s_rec[SETTINGS_APRS_MODE_OFFSET] = 0
                    if "aprs_mute" in msg and msg["aprs_mute"] is not None:
                        s_rec[SETTINGS_APRS_MUTE_OFFSET] = 1 if msg["aprs_mute"] else 0
                    if "aprs_fixed" in msg and msg["aprs_fixed"] is not None:
                        if bool(msg["aprs_fixed"]):
                            s_rec[SETTINGS_FLAGS_OFFSET] |= SETTINGS_APRS_FIXED_MASK
                        else:
                            s_rec[SETTINGS_FLAGS_OFFSET] &= ~SETTINGS_APRS_FIXED_MASK
                    self.link.write(self.fl.SETTINGS, 0, bytes(s_rec))
            if isinstance(msg.get("cfg"), dict) and msg["cfg"]:
                a_rec = bytearray(self.link.read(self.fl.APRS, 0))
                _patch_aprs_cfg(a_rec, msg["cfg"])
                self.link.write(self.fl.APRS, 0, bytes(a_rec))
            snap = self.poll_aprs_snapshot_locked()
            return {"type": "ack", "ok": True, "cmd": cmd, "aprs": snap, "message": "APRS configuration saved to radio."}

        if cmd == "rad950_pwr":
            req = msg.get("power")
            is_flea = self.flea_only or str(req).lower() == "flea" or req == 0x80
            pwr = 0x80 if is_flea else max(0, min(2, int(req or 0)))
            cur_band = (self.last_state or {}).get("band") or (self.last_state or {}).get("freq_hz")
            lbl = "Flea 0V (DAC2=0V)" if pwr == 0x80 else format_tx_power_label(cur_band, pwr)
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "power": pwr, "message": f"[DEMO] Digital TX Power set to {lbl}"}
            self.link.ok(PHASED_IQ, bytes([20, pwr]))
            if msg.get("sync_wspr_dbm"):
                cal = lookup_band_tx_power(cur_band, pwr)
                target_dbm = cal[1] if cal else [23.0, 27.0, 30.0][pwr]
                dbm_idx = nearest_wspr_dbm_idx(target_dbm)
                self.link.ok(PHASED_IQ, bytes([15, 3, dbm_idx]))
            return {"type": "ack", "ok": True, "cmd": cmd, "power": pwr, "message": f"TX Power set to {lbl}"}

        if cmd == "rad950_bw":
            bw = max(0, min(2, int(msg.get("bw") if msg.get("bw") is not None else 1)))
            lbl = ["2.2 kHz", "3.0 kHz", "4.0 kHz"][bw]
            if self.demo:
                return {"type": "ack", "ok": True, "cmd": cmd, "bw": bw, "message": f"[DEMO] RF Filter (HW) set to {lbl}"}
            self.link.ok(PHASED_IQ, bytes([21, bw]))
            self.wf_marker = 2 if bw == 2 else (3 if bw == 1 else 1)
            return {"type": "ack", "ok": True, "cmd": cmd, "bw": bw, "message": f"RF Filter (HW) set to {lbl}"}

        if cmd == "spot_config":
            pskr_en = msg.get("pskr_enabled")
            wn_en = msg.get("wsprnet_enabled")
            call = str(msg.get("call") or "").strip().upper()
            grid = str(msg.get("grid") or "").strip().upper()
            self.spots.configure(
                pskr_enabled=None if pskr_en is None else bool(pskr_en),
                wsprnet_enabled=None if wn_en is None else bool(wn_en),
                call=call,
                grid=grid,
            )
            sp_st = self.spots.status_dict()
            if isinstance(self.last_state, dict):
                self.last_state["spotting"] = sp_st
            return {"type": "ack", "ok": True, "cmd": cmd, "spotting": sp_st}

        if cmd == "spot_submit":
            items = msg.get("spots")
            if not isinstance(items, list):
                items = [msg] if msg.get("call") else []
            pskr_n = 0
            wn_n = 0
            tel_n = 0
            for sp in items[:40]:
                if not isinstance(sp, dict):
                    continue
                res = self.spots.submit_spot(sp)
                if res["pskr"]:
                    pskr_n += 1
                if res["wsprnet"]:
                    wn_n += 1
                if res["telnet"]:
                    tel_n += 1
            return {
                "type": "ack",
                "ok": True,
                "cmd": cmd,
                "accepted": {"pskr": pskr_n, "wsprnet": wn_n, "telnet": tel_n},
            }

        return {"type": "ack", "ok": False, "cmd": cmd, "error": f"Unhandled command: {cmd}"}


# ==================== MAIN ASYNC RELAY LOOP ====================

def mint_invite_url(base_url: str, session_id: str, station_secret: str) -> str:
    """Mint a single-use, 10-minute 1-click login link using URL fragment (#invite=...)."""
    try:
        endpoint = f"{base_url.rstrip('/')}/api/remote/{urllib.parse.quote(session_id)}/invite"
        req = urllib.request.Request(
            endpoint,
            data=b"{}",
            headers={
                "Content-Type": "application/json",
                "X-Station-Secret": station_secret,
            },
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=5) as resp:
            data = json.loads(resp.read().decode("utf-8", errors="replace"))
            inv = str(data.get("invite") or "").strip()
            if inv:
                return f"{base_url.rstrip('/')}/remote/{session_id}#invite={inv}"
    except Exception:
        pass
    return ""


async def run_tci_relay(args: argparse.Namespace) -> None:
    """Expose any remote Hiram session (CLI or Chrome Web Serial host) locally as a TCI 1.9 server."""
    from tci_server import RemoteRelayTciAdapter, TciServer  # noqa: PLC0415

    tci_port = int(args.tci_port or 50001)
    tci_host = args.tci_host if args.tci_host_explicit else "127.0.0.1"
    adapter = RemoteRelayTciAdapter(
        args.tci_relay,
        pin=args.pin or "",
        base_url=args.url,
        ws_client_cls=SimpleWsClient,
        ssl_ctx_fn=build_ssl_context,
    )
    if not adapter.invite and not adapter.pin:
        raise SystemExit("Error: --tci-relay requires --pin <6-digit PIN> (or a 1-click #invite=... URL).")

    srv = TciServer(adapter, host=tci_host, port=tci_port)
    adapter.attach_server(srv)
    await srv.start()

    print("=" * 68)
    print("  Hiram Remote -> Local TCI 1.9 Bridge")
    print("=" * 68)
    print(f"  Remote    : {adapter.base_url}/remote/{adapter.session_id}")
    print(f"  TCI 1.9   : ws://{srv.host}:{srv.port}  ({srv.display_url()})")
    print("  Clients   : WSJT-X Improved, JTDX, RUMlogNG, Log4OM, SDC, VarAC")
    print("=" * 68)
    sys.stdout.flush()

    stop_evt = asyncio.Event()
    try:
        await adapter.run_forever(stop_evt)
    finally:
        stop_evt.set()
        await srv.stop()


async def run_bridge(args: argparse.Namespace) -> None:
    from tci_server import LocalRadioTciAdapter, TciServer  # noqa: PLC0415

    session_id = args.session or str(uuid.uuid4())
    pin = args.pin or f"{secrets.randbelow(1_000_000):06d}"
    station_secret = secrets.token_hex(24)
    pin_salt = secrets.token_hex(12)
    pin_hash = hashlib.sha256(f"{pin_salt}:{pin}".encode("utf-8")).hexdigest()

    base_url = args.url.rstrip("/")
    ws_base = base_url.replace("https://", "wss://", 1).replace("http://", "ws://", 1)
    public_url = f"{base_url}/remote/{session_id}"

    backend = RadioBackend(args)
    backend.session_id = session_id
    backend.connect()
    if backend.spots.telnet is not None:
        await backend.spots.telnet.start()

    tci_adapter = LocalRadioTciAdapter(backend)
    tci_default_port = int(args.tci_port or 50001)
    tci_srv = TciServer(tci_adapter, host=args.tci_host, port=tci_default_port)
    backend.tci_server = tci_srv
    if args.tci_port > 0 or args.tci_only:
        await tci_srv.start()

    tx_policy = "TX ARMED (RF LIVE)" if backend.allow_tx else ("FLEA 0V ONLY (DAC2=0V)" if backend.flea_only else "RX-ONLY")
    print("=" * 68)
    print("  Hiram Local TCI 1.9 Server" if args.tci_only else "  Hiram Web Remote Bridge")
    print("=" * 68)
    if not args.tci_only:
        print(f"  URL       : {public_url}")
        print(f"  PIN       : {pin}")
    print(f"  Station   : {backend.station_name} ({backend.port_desc})")
    print(f"  TX Policy : {tx_policy}")
    if tci_srv.running:
        print(f"  TCI 1.9   : ws://{tci_srv.host}:{tci_srv.port}  ({tci_srv.display_url()})")
    if backend.spots.telnet is not None:
        print(f"  Telnet DX : telnet://{backend.spots.telnet.host}:{backend.spots.telnet.port} ({backend.spots.telnet.spotter_call or 'HIRAM'}-#)")
    if backend.spots.pskr.enabled or backend.spots.wsprnet.enabled:
        print(f"  Spotting  : PSKReporter={'ON' if backend.spots.pskr.enabled else 'off'}  WSPRnet={'ON' if backend.spots.wsprnet.enabled else 'off'}")
    print("=" * 68)
    sys.stdout.flush()

    async def handle_tci_server_set(msg: dict[str, Any]) -> dict[str, Any]:
        want_en = bool(msg.get("enabled"))
        want_port = int(msg.get("port") or tci_srv.port or 50001)
        want_port = max(1024, min(65535, want_port))
        want_host = str(msg.get("host") or tci_srv.host or "0.0.0.0").strip() or "0.0.0.0"
        try:
            if want_en:
                if tci_srv.running and (tci_srv.port != want_port or tci_srv.host != want_host):
                    await tci_srv.stop()
                tci_srv.port = want_port
                tci_srv.host = want_host
                if not backend.audio_stream_active:
                    await asyncio.to_thread(backend.ensure_audio_stream)
                if not tci_srv.running:
                    await tci_srv.start()
            else:
                if tci_srv.running:
                    await tci_srv.stop()
            return {"type": "ack", "ok": True, "cmd": "tci_server_set", "tci_server": tci_srv.status_dict()}
        except Exception as exc:
            return {"type": "ack", "ok": False, "cmd": "tci_server_set", "error": str(exc)[:120], "tci_server": tci_srv.status_dict()}

    # Local-only TCI 1.9 mode (no cloud relay connection)
    if args.tci_only:
        stop_local = asyncio.Event()

        async def local_poll_loop() -> None:
            while not stop_local.is_set():
                try:
                    await asyncio.to_thread(backend.poll_state)
                    await tci_srv.notify_state(tci_adapter.get_snapshot())
                except Exception as exc:
                    print(f"[tci-poll] {exc}", file=sys.stderr)
                await asyncio.sleep(args.poll_interval)

        async def local_audio_loop() -> None:
            while not stop_local.is_set():
                try:
                    if backend.demo and backend.tci_audio_clients_active:
                        # Subtle -45 dBFS demo noise + 1 kHz tone for offline TCI testing
                        t0 = time.monotonic()
                        chunk = [int(220 * math.sin(2 * math.pi * 1000.0 * (t0 + i / 12000.0))) for i in range(256)]
                        await tci_srv.push_rx_pcm_12k(chunk)
                        await asyncio.sleep(256 / 12000.0)
                    elif backend.audio_stream_active or backend.voice_tx_active:
                        await asyncio.to_thread(backend.drain_audio_frames)
                        for ch in backend.pop_tci_pcm_chunks():
                            await tci_srv.push_rx_pcm_12k(ch)
                        await asyncio.sleep(0.015)
                    else:
                        await asyncio.sleep(0.1)
                except Exception:
                    await asyncio.sleep(0.1)

        try:
            await asyncio.gather(local_poll_loop(), local_audio_loop())
        finally:
            stop_local.set()
            await tci_srv.stop()
            if backend.spots.telnet is not None:
                await backend.spots.telnet.stop()
            backend.close()
        return

    qs = urllib.parse.urlencode({
        "name": backend.station_name,
        "call": args.call or "",
        "grid": args.grid or "",
        "allow_tx": "1" if backend.allow_tx else "0",
        "flea_only": "1" if backend.flea_only else "0",
    })
    ws_url = f"{ws_base}/api/remote/{session_id}/station?{qs}"
    headers = {
        "X-Station-Secret": station_secret,
        "X-Pin-Salt": pin_salt,
        "X-Pin-Hash": pin_hash,
    }

    backoff = 1.5
    printed_invite = False
    try:
        while True:
            ws: SimpleWsClient | None = None
            try:
                ws = await SimpleWsClient.connect(ws_url, headers=headers)
                backoff = 1.5
                print(f"[{time.strftime('%H:%M:%S')}] Connected to {base_url} relay.")
                if not printed_invite:
                    printed_invite = True
                    inv_url = await asyncio.to_thread(mint_invite_url, base_url, session_id, station_secret)
                    if inv_url:
                        print(f"  1-Click   : {inv_url}")
                        print("              (single-use · expires in 10 min · fragment-only)")
                        if getattr(args, "open_browser", False):
                            try:
                                import webbrowser
                                webbrowser.open(inv_url)
                            except Exception:
                                pass
                sys.stdout.flush()

                stop_evt = asyncio.Event()

                async def poll_loop() -> None:
                    while not stop_evt.is_set() and ws and not ws.closed:
                        try:
                            st = await asyncio.to_thread(backend.poll_state)
                            await ws.send_text(json.dumps(st))
                            if tci_srv.running:
                                await tci_srv.notify_state(tci_adapter.get_snapshot())
                        except Exception as exc:
                            print(f"[poll] {exc}", file=sys.stderr)
                            stop_evt.set()
                            break
                        await asyncio.sleep(args.poll_interval)

                async def wf_loop() -> None:
                    while not stop_evt.is_set() and ws and not ws.closed:
                        try:
                            if backend.demo:
                                await ws.send_binary(backend.demo_waterfall_frame())
                                if tci_srv.running and backend.tci_audio_clients_active:
                                    t0 = time.monotonic()
                                    chunk = [int(220 * math.sin(2 * math.pi * 1000.0 * (t0 + i / 12000.0))) for i in range(512)]
                                    await tci_srv.push_rx_pcm_12k(chunk)
                                await asyncio.sleep(0.12)
                            elif backend.audio_stream_active or backend.voice_tx_active or (backend.tci_rx.active and backend.tci_rx.connected):
                                a_frames, w_frames = await asyncio.to_thread(backend.drain_audio_frames)
                                transitioning = backend.in_transition or time.monotonic() < backend.transition_until
                                if not transitioning:
                                    for af in a_frames:
                                        await ws.send_binary(af)
                                    for wf in w_frames:
                                        await ws.send_binary(wf)
                                        backend.wf_frames_sent += 1
                                        if backend.wf_frames_sent == 1:
                                            print(f"[{time.strftime('%H:%M:%S')}] Streaming live 384-bin waterfall frames.")
                                            sys.stdout.flush()
                                    if tci_srv.running:
                                        for ch in backend.pop_tci_pcm_chunks():
                                            await tci_srv.push_rx_pcm_12k(ch)
                                await asyncio.sleep(0.02)
                            else:
                                await asyncio.sleep(0.5)
                        except Exception:
                            stop_evt.set()
                            break

                async def ping_loop() -> None:
                    while not stop_evt.is_set() and ws and not ws.closed:
                        await asyncio.sleep(20)
                        try:
                            await ws.send_text(json.dumps({"type": "ping"}))
                            if backend.spots.pskr.enabled:
                                await asyncio.to_thread(backend.spots.pskr.flush)
                        except Exception:
                            stop_evt.set()
                            break

                async def recv_loop() -> None:
                    while not stop_evt.is_set() and ws and not ws.closed:
                        msg = await ws.recv()
                        if msg is None:
                            stop_evt.set()
                            break
                        if isinstance(msg, bytes):
                            if len(msg) >= 3 and msg[0] == VOICE_TX_FRAME_TYPE:
                                backend.enqueue_voice_tx(msg[2:])
                            continue
                        if not isinstance(msg, str):
                            continue
                        try:
                            data = json.loads(msg)
                        except Exception:
                            continue
                        mtype = data.get("type")
                        if mtype == "cmd":
                            if data.get("cmd") == "tci_server_set":
                                ack = await handle_tci_server_set(data)
                            else:
                                ack = await asyncio.to_thread(backend.execute_cmd, data)
                            await ws.send_text(json.dumps(ack))
                            # Immediately push fresh state after command
                            st = await asyncio.to_thread(backend.poll_state)
                            await ws.send_text(json.dumps(st))
                            if tci_srv.running:
                                await tci_srv.notify_state(tci_adapter.get_snapshot())
                        elif mtype == "clients":
                            print(f"[{time.strftime('%H:%M:%S')}] Connected web browsers: {data.get('count', 0)}")
                            sys.stdout.flush()

                tasks = [
                    asyncio.create_task(poll_loop()),
                    asyncio.create_task(wf_loop()),
                    asyncio.create_task(ping_loop()),
                    asyncio.create_task(recv_loop()),
                    asyncio.create_task(backend.tci_rx.run_loop(stop_evt)),
                ]
                done, pending = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
                stop_evt.set()
                for t in pending:
                    t.cancel()
                for t in done:
                    try:
                        t.result()
                    except Exception:
                        pass
            except KeyboardInterrupt:
                raise
            except Exception as exc:
                print(f"[{time.strftime('%H:%M:%S')}] Relay disconnected ({exc}); reconnecting in {backoff:.1f}s...", file=sys.stderr)
            finally:
                if ws is not None:
                    await ws.close()
            await asyncio.sleep(backoff)
            backoff = min(15.0, backoff * 1.5)
    finally:
        await tci_srv.stop()
        if backend.spots.telnet is not None:
            await backend.spots.telnet.stop()
        backend.close()


def main() -> None:
    ap = argparse.ArgumentParser(description="Hiram Web Remote USB-to-Internet Bridge & TCI 1.9 Server CLI")
    ap.add_argument("--port", default="auto", help="Radio serial port (/dev/cu.usbserial-..., tcp:HOST:PORT, ble:..., or auto)")
    ap.add_argument("--radio-pin", default=None, help="Optional BLE PIN if connecting over Bluetooth")
    ap.add_argument("--url", default="https://hiramfirmware.org", help="Relay base URL (default: https://hiramfirmware.org)")
    ap.add_argument("--session", default="", help="Optional fixed session UUID (default: random UUIDv4)")
    ap.add_argument("--pin", default="", help="Optional fixed access PIN (default: random 6-digit PIN; required for --tci-relay unless using #invite URL)")
    ap.add_argument("--name", default="", help="Station display name")
    ap.add_argument("--call", default="", help="Optional callsign override")
    ap.add_argument("--grid", default="", help="Optional 4-char Maidenhead grid override")
    ap.add_argument("--rx-only", action="store_true", help="Disable all remote transmit commands (monitoring only)")
    ap.add_argument("--flea-only", action="store_true", help="Cap remote TX at Flea 0V (DAC2=0V, zero external PA drive)")
    ap.add_argument("--allow-tx", action="store_true", help="(Default) Allow remote RF transmission (requires antenna or 50-ohm dummy load)")
    ap.add_argument("--audio", action="store_true", help="Enable USB receive audio streaming when requested by browser")
    ap.add_argument("--poll-interval", type=float, default=0.75, help="Radio UI poll interval in seconds (default: 0.75)")
    ap.add_argument("--pskr", action="store_true", help="Enable PSKReporter (UDP/IPFIX) spot submission on startup")
    ap.add_argument("--wsprnet", action="store_true", help="Enable WSPRnet HTTP spot submission on startup")
    ap.add_argument("--telnet-port", type=int, default=0, help="Start private RBN/DX-Cluster Telnet server on TCP PORT (e.g. 7300)")
    ap.add_argument("--telnet-host", default="0.0.0.0", help="Bind address for private Telnet server (default: 0.0.0.0)")
    ap.add_argument("--tci-port", type=int, default=0, help="Expose radio as a TCI 1.9 WebSocket transceiver on TCP PORT (e.g. 50001)")
    ap.add_argument("--tci-host", default=None, help="Bind address for TCI 1.9 server (default: 0.0.0.0, or 127.0.0.1 with --tci-relay)")
    ap.add_argument("--tci-only", action="store_true", help="Run local TCI 1.9 server without connecting to the cloud Web Remote relay")
    ap.add_argument("--tci-relay", default="", help="Connect to an existing remote Hiram session URL or UUID (CLI or browser-hosted) and expose it locally as TCI 1.9")
    ap.add_argument("--open", dest="open_browser", action="store_true", help="Open browser automatically with a single-use 1-click login link")
    ap.add_argument("--demo", action="store_true", help="Run in simulated offline demo mode without a physical radio")
    args = ap.parse_args()
    args.tci_host_explicit = args.tci_host is not None
    if args.tci_host is None:
        args.tci_host = "0.0.0.0"

    def _on_sigterm(_signum: int, _frame: Any) -> None:
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, _on_sigterm)
    try:
        if args.tci_relay:
            asyncio.run(run_tci_relay(args))
        else:
            asyncio.run(run_bridge(args))
    except KeyboardInterrupt:
        print("\nStopped Hiram Web Remote Bridge.")


if __name__ == "__main__":
    main()
