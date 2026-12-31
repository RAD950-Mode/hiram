#!/usr/bin/env python3
"""Two-radio over-the-air pre-release smoke test for Linear Satellite BFO RX.

Catches regressions across linear-satellite BFO reception:
  1. Frozen/untuneable or wrong-sign BFO (REG_38/39 without tx_on VCO re-latch)
  2. Half-width 6.25 kHz REG_43 IF filter starving the BFO carrier (splatter/spurs)
  3. Speaker AF gain / PA2 rail clipping on noise or signal
  4. Skipped sat_tick() on linear satellites (dead S-meter: rssi=-127, open=0)
  5. Residual 700 Hz CW pitch offset in SSB voice mode (checks signed hd=0 -> hd=1 -> hd=0 shift)

Safety & verification guarantees:
  - Explicitly requests an uncompressed TX session (`want_lz = False`) before `HELLO` and
    verifies `lz is None`, avoiding firmware compression fault latches on damaged serial frames.
  - Verifies initial TX idle (`keyed=-`) using a non-exiting bounded status query (`ask`) before
    taking ownership. Marks possible TX BEFORE submitting any key frame; on uncertain writes or
    stop retries, emits a COBS `0x00` frame delimiter to flush any partial/truncated fragment,
    retries bounded stop up to 3 times (never replaying a start), verifies `stop_seq` ACK and
    observed `keyed=-` idle, and emits an explicit OPERATOR ALERT (exit 2) if unresolved even
    when cleanup or port close raises.
  - Disables automated `--flea` runs until firmware exposes observable flea SubHz status and
    a flea watchdog; enforces `0..=255` PA and amateur 2m/70cm `dn_nom ± 15 kHz` bounds.
  - Requires a complete initial operator snapshot (`lin`, `trim`, `hd`, `dn_nom`) before any
    mutation, tracks possibly applied changes BEFORE sending, verifies genuine fresh radio
    telemetry (`poll_ok_seq` when published, rejecting identical cached repeats), attempts each
    restore step independently on exit, and fails the verdict on any restore error (preserving
    TX OPERATOR ALERT exit 2 priority).

Note: Reported `snr_db` is fundamental peak relative to the median FFT bin across 300..3100 Hz
(not integrated audio SNR).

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
import copy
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
    if flea:
        raise ValueError(
            "Automated --flea TX is disabled until firmware exposes observable flea SubHz state in UI status and a flea watchdog"
        )
    if not isinstance(pa, int) or isinstance(pa, bool) or not (0 <= pa <= 255):
        raise ValueError(f"Invalid --tx-pa={pa!r}: must be an integer in 0..=255")


class TxController:
    """Validated SubHzTx lifecycle controller with COBS framing recovery, bounded retries, and non-exiting idle checks."""

    def __init__(self, lk: fl.Link, dn_nom_hz: int, pa: int, flea: bool):
        validate_tx_pa(pa, flea)
        if getattr(lk, "lz", None) is not None:
            raise RuntimeError("TX link negotiated compression (lz != None); uncompressed TX session is required")
        self.lk = lk
        self.dn_nom_hz = dn_nom_hz
        self.pa = pa
        self.flea = flea
        self.pending_seqs: list[int] = []
        self.keyed = False
        self.uncertain_tx = False
        self.verified_idle = False

    def _write_delimiter(self) -> None:
        port = getattr(self.lk, "p", None)
        if port is not None and hasattr(port, "write"):
            port.write(b"\x00")
            if hasattr(self.lk, "sent_at"):
                self.lk.sent_at = time.time()

    def _query_ui_status(self, context: str) -> str:
        """Bounded non-exiting UI status query (`ask` preferred; catches SystemExit on legacy mocks)."""
        ask_fn = getattr(self.lk, "ask", None)
        if callable(ask_fn):
            try:
                status, rest = ask_fn(fl.UI, bytes([2]))
            except (Exception, SystemExit) as exc:
                raise RuntimeError(f"TX UI status request failed during {context}: {exc}") from exc
            if status != 0:
                sname = fl.STATUS[status] if isinstance(status, int) and 0 <= status < len(fl.STATUS) else str(status)
                raise RuntimeError(f"TX UI status rejected during {context}: status={status} ({sname})")
            return rest.decode("utf-8", "replace").strip() if isinstance(rest, (bytes, bytearray)) else str(rest)
        ok_fn = getattr(self.lk, "ok", None)
        if callable(ok_fn):
            try:
                st_raw = ok_fn(fl.UI, bytes([2]))
            except (Exception, SystemExit) as exc:
                raise RuntimeError(f"TX UI status failed during {context}: {exc}") from exc
            return st_raw.decode("utf-8", "replace").strip() if isinstance(st_raw, (bytes, bytearray)) else str(st_raw)
        raise RuntimeError(f"TX link provides neither ask() nor ok(); cannot verify idle ({context})")

    def verify_idle(self, context: str = "check") -> None:
        st_txt = self._query_ui_status(context)
        if "keyed=-" not in st_txt:
            raise RuntimeError(f"TX radio did not report observed idle (keyed=-) during {context}: {st_txt!r}")
        self.verified_idle = True

    def key(self, freq_hz: int, ack_timeout_s: float = 1.5) -> int:
        validate_tx_freq(int(freq_hz), self.dn_nom_hz)
        # Record possible TX BEFORE transmitting bytes so any host exception after peer acceptance
        # or mid-frame truncation guarantees bounded delimiter + stop_and_verify() in finally:.
        self.keyed = True
        self.verified_idle = False
        try:
            seq = self.lk.send(PHASED_IQ, struct.pack("<BIBBBB", 8, int(freq_hz), 0, 0, self.pa, 1))
        except (Exception, SystemExit):
            self.uncertain_tx = True
            raise
        if not isinstance(seq, int):
            self.uncertain_tx = True
            raise RuntimeError(f"TX link did not return a frame sequence number: {seq!r}")
        seq_b = seq & 0xFF
        got: dict[int, int] = {}
        deadline = time.monotonic() + ack_timeout_s
        while True:
            for item in self.lk.answers():
                if len(item) >= 3 and item[0] == PHASED_IQ_ANS:
                    got[item[1] & 0xFF] = item[2]
            if seq_b in got or time.monotonic() >= deadline:
                break
            time.sleep(0.02)
        status = got.get(seq_b)
        if status != 0:
            # Delivery failed or peer explicitly rejected this key/refresh: mark wire uncertain
            # so finally: flushes a delimiter and verifies idle, and abort immediately (no successor).
            self.uncertain_tx = True
            raise RuntimeError(
                f"TX key/refresh delivery failed: seq={seq_b} status={status!r}, seen={got}"
            )
        return seq_b

    def stop_and_verify(self, max_attempts: int = 3) -> None:
        """Deliver an independent, COBS-delimited stop frame with bounded retries and observed-idle check.

        Preserves any failed/missing prior TX key/refresh delivery across stop retries: once the
        radio is confirmed safely idle, raises the preserved delivery failure (exit 1, no operator
        alert) so callers never certify a failed refresh as a pass. If stop/idle cannot be verified
        after `max_attempts`, leaves `uncertain_tx = True` and raises (exit 2 + operator alert).
        """
        last_err: Exception | None = None
        prior_tx_err: str | None = None
        # Snapshot strict-mode pending seqs from clean sends; if uncertain_tx is set, a truncated/damaged
        # prior frame may never receive its own ACK, so we require stop_seq ACK + observed idle instead.
        strict_pending = [] if self.uncertain_tx else list(self.pending_seqs)
        self.pending_seqs.clear()
        got: dict[int, int] = {}

        for attempt in range(max_attempts):
            try:
                if self.uncertain_tx or attempt > 0:
                    # Flush any partial/truncated COBS fragment on the wire with an explicit 0x00 delimiter
                    # before sending a clean standalone stop frame (never replays a start frame).
                    self._write_delimiter()
                stop_seq = self.lk.send(PHASED_IQ, bytes([8, 0]))
                if not isinstance(stop_seq, int):
                    raise RuntimeError(f"TX stop did not return a frame sequence number: {stop_seq!r}")
                stop_seq &= 0xFF
                want_seqs = (strict_pending + [stop_seq]) if (attempt == 0 and strict_pending) else [stop_seq]
                time.sleep(0.35)
                deadline = time.monotonic() + 2.0
                while True:
                    for item in self.lk.answers():
                        if len(item) >= 3 and item[0] == PHASED_IQ_ANS:
                            got[item[1] & 0xFF] = item[2]
                    if all(s in got for s in want_seqs) or time.monotonic() >= deadline:
                        break
                    time.sleep(0.05)
                if attempt == 0 and strict_pending:
                    pend_missing = [s for s in strict_pending if s not in got]
                    pend_bad = {s: got[s] for s in strict_pending if s in got and got[s] != 0}
                    if pend_missing or pend_bad:
                        prior_tx_err = (
                            f"TX key/refresh delivery failed before stop: "
                            f"missing_seqs={pend_missing}, non_ok_status={pend_bad}, seen={got}"
                        )
                stop_status = got.get(stop_seq)
                if stop_status != 0:
                    raise RuntimeError(
                        f"TX stop correlation failed (attempt {attempt + 1}/{max_attempts}): "
                        f"stop_seq={stop_seq} status={stop_status!r}, seen={got}"
                    )
                self.verify_idle(context="post-stop")
                self.keyed = False
                self.uncertain_tx = False
                if prior_tx_err is not None:
                    raise RuntimeError(prior_tx_err)
                return
            except (Exception, SystemExit) as exc:
                if not self.keyed and not self.uncertain_tx and prior_tx_err is not None:
                    # TX is verified safely idle, but a prior key/refresh failed -> propagate failure now.
                    raise
                last_err = exc if isinstance(exc, Exception) else RuntimeError(str(exc))
                # Any failed stop attempt leaves wire state potentially dirty -> force delimiter on retry
                self.uncertain_tx = True
                if attempt + 1 < max_attempts:
                    time.sleep(0.15)
        assert last_err is not None
        raise last_err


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


def parse_if_filter(toast: str) -> str | None:
    """Extract active linear-sat IF filter name ('SSB', 'NAR', 'WID') from a radio toast string."""
    if "IF Filter:" not in toast:
        return None
    tail = toast.split("IF Filter:", 1)[1].strip().upper()
    for name in ("SSB", "NAR", "WID"):
        if tail.startswith(name):
            return name
    return None


async def wait_fresh_state(
    rx: RemoteRxClient,
    after_seq: int,
    after_poll_ok: int | None = None,
    prev_snapshot: dict | None = None,
    pred=None,
    timeout_s: float = 3.0,
) -> dict:
    """Wait for a genuinely fresh RX state backed by a live, advancing `poll_ok_seq` counter."""
    t0 = time.monotonic()
    last_fresh: dict | None = None
    while True:
        cur = rx.state
        cur_poll_ok = cur.get("poll_ok_seq")
        if cur_poll_ok is None:
            raise RuntimeError("RX telemetry missing required poll_ok_seq (update hiram_remote.py)")
        if rx.state_seq > after_seq:
            is_fresh = (after_poll_ok is None) or (int(cur_poll_ok) > int(after_poll_ok))
            if is_fresh:
                last_fresh = cur
                if pred is None or pred(cur):
                    return cur
        if time.monotonic() - t0 >= timeout_s:
            if last_fresh is not None and pred is not None:
                return last_fresh
            raise RuntimeError(
                f"Timed out waiting for fresh RX state (seq={rx.state_seq}, "
                f"poll_ok_seq={cur_poll_ok!r}, after_poll_ok={after_poll_ok!r}, "
                f"cached_repeat={prev_snapshot is not None and cur == prev_snapshot})"
            )
        await asyncio.sleep(0.05)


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
        headers={"Content-Type": "application/json", "User-Agent": "hiram-sat-bench/2.2"},
        method="POST",
    )
    tok = json.loads(urllib.request.urlopen(auth_req, timeout=10).read().decode())["token"]
    ws_base = base_url.replace("https://", "wss://").replace("http://", "ws://")
    ws = await SimpleWsClient.connect(
        f"{ws_base}/api/remote/{room_id}/client?token={tok}",
        headers={"User-Agent": "hiram-sat-bench/2.2"},
    )
    rx = RemoteRxClient(ws)
    await rx.start()

    tx_port = fl.Port(args.tx_port)
    tx_lk = fl.Link(tx_port)
    # Explicitly disable LZ compression BEFORE HELLO so a damaged serial frame can never trip
    # firmware Zip fault-latching on subsequent SubHz stop commands.
    tx_lk.want_lz = False
    tx_lk.hello(b"sat_bench_tx")
    if getattr(tx_lk, "lz", None) is not None:
        print("FAIL: TX link enabled compression despite want_lz=False; aborting before TX")
        try:
            tx_port.close()
        except Exception:
            pass
        await rx.close()
        return 1

    failures: list[str] = []
    tx_ctrl: TxController | None = None
    orig_hd: int | None = None
    orig_trim_hz: int | None = None
    orig_audio: bool | None = None
    changed_hd = False
    changed_trim = False
    changed_audio = False
    orig_filter = "SSB"
    filter_dirty = False
    last_filter_seq = 0
    last_filter_poll: int | None = None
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
            seq0 = rx.state_seq
            await require_cmd(rx, {"cmd": "switch_mode", "mode": "sat"}, "switch_mode sat")
            for _ in range(60):
                s = rx.state.get("sat") or {}
                if rx.state_seq > seq0 and s.get("state") == "ready" and s.get("done") == s.get("all") and s.get("pass_list"):
                    break
                await asyncio.sleep(0.25)
            passes = (rx.state.get("sat") or {}).get("pass_list") or []
            sat_entry = next(
                (p for p in passes if (p.get("name") or "").strip().upper() == want_name and bool(p.get("lin"))),
                None,
            )
            if sat_entry is None:
                print(f"FAIL: exact linear satellite {args.sat!r} not found in pass list")
                return 1
            seq_open = rx.state_seq
            poll_open = rx.state.get("poll_ok_seq")
            await require_cmd(rx, {"cmd": "sat_set", "open_pass": sat_entry["idx"]}, f"open_pass {args.sat}")
            await wait_fresh_state(rx, seq_open, after_poll_ok=poll_open, timeout_s=3.0)

        # Require a COMPLETE initial snapshot (including live poll_ok_seq & audio_enabled) BEFORE mutating!
        if rx.state.get("poll_ok_seq") is None or rx.state.get("audio_enabled") is None:
            print(
                f"FAIL: incomplete initial RX telemetry (need poll_ok_seq and audio_enabled before mutating; "
                f"update hiram_remote.py): poll_ok_seq={rx.state.get('poll_ok_seq')!r}, "
                f"audio_enabled={rx.state.get('audio_enabled')!r}"
            )
            return 1
        sat0 = rx.state.get("sat") or {}
        if (sat0.get("name") or "").strip().upper() != want_name or not bool(sat0.get("lin")):
            print(f"FAIL: initial RX state did not confirm linear pass {args.sat!r} with explicit lin=1 (got sat={sat0!r})")
            return 1
        if sat0.get("trim") is None or sat0.get("hd") is None or sat0.get("dn_nom") is None:
            print(f"FAIL: incomplete initial RX snapshot (need trim, hd, dn_nom before mutating): sat={sat0!r}")
            return 1
        orig_trim_hz = int(sat0["trim"])
        orig_hd = int(sat0["hd"])
        orig_audio = bool(rx.state["audio_enabled"])
        init_toast_filter = parse_if_filter(str(rx.state.get("toast") or ""))
        if init_toast_filter is not None:
            orig_filter = init_toast_filter

        # Track possibly applied mutations BEFORE sending commands so a lost ACK still triggers cleanup!
        seq_setup = rx.state_seq
        poll_setup = rx.state.get("poll_ok_seq")
        snap_before_setup = copy.deepcopy(rx.state)
        if orig_hd != 0:
            changed_hd = True
        await require_cmd(rx, {"cmd": "sat_set", "hd": 0}, "set hd=0 (SSB)")
        if orig_trim_hz != 0:
            changed_trim = True
        await require_cmd(rx, {"cmd": "sat_set", "trim_hz": 0}, "set trim_hz=0")
        if orig_audio is not True:
            changed_audio = True
            await require_cmd(rx, {"cmd": "audio_enable", "enabled": True}, "audio_enable True")
        await asyncio.sleep(0.5)
        fresh_state = await wait_fresh_state(
            rx,
            seq_setup,
            after_poll_ok=poll_setup,
            prev_snapshot=snap_before_setup,
            timeout_s=3.0,
        )

        sat = fresh_state.get("sat") or {}
        sat_name = (sat.get("name") or "").strip()
        if sat_name.upper() != want_name or not bool(sat.get("lin")):
            print(f"FAIL: fresh RX state did not confirm linear pass {args.sat!r} with explicit lin=1 (got sat={sat!r})")
            return 1
        if sat.get("hd") not in (0, False):
            print(f"FAIL: fresh RX state did not confirm hd=0 SSB mode (got hd={sat.get('hd')!r})")
            return 1
        if sat.get("trim") != 0:
            print(f"FAIL: fresh RX state did not confirm trim=0 Hz (got trim={sat.get('trim')!r})")
            return 1
        dn_nom_raw = sat.get("dn_nom")
        if dn_nom_raw is None:
            print(f"FAIL: missing dn_nom in fresh RX telemetry (refusing fallback): sat={sat!r}")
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

        # Preflight Check 3: Verify TX radio is initially idle (`keyed=-`) BEFORE taking TX ownership
        tx_ctrl = TxController(tx_lk, dn_nom_hz=dn_nom_hz, pa=args.tx_pa, flea=getattr(args, "flea", False))
        tx_ctrl.verify_idle(context="pre-ownership")
        print("  PASS: TX radio confirmed initially idle (keyed=-)")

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
        f_tx = f_bfo + 1400
        validate_tx_freq(f_tx, dn_nom_hz)
        print(f"  Live SSB BFO={f_bfo/1e6:.6f} MHz -> Locked USB TX={f_tx/1e6:.6f} MHz (BFO + 1400 Hz)")

        # Check 3: Signed SSB (hd=0) -> CW (hd=1) -> SSB (hd=0) pitch shift (+700 Hz expected for USB)
        tx_ctrl.key(f_tx)
        await asyncio.sleep(0.45)
        pcm_ssb = await rx.record(0.50); require_samples(pcm_ssb, 0.50, "SSB hd=0")
        st_ssb = analyze_pcm(pcm_ssb)
        changed_hd = True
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

        # Sweep all 3 BW modes with fresh verified TX key/stop per sweep, signed tracking, and fresh toast readback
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
                changed_trim = True
                await require_cmd(rx, {"cmd": "sat_set", "trim_hz": tr}, f"{label} trim={tr}")
                await asyncio.sleep(0.32)
                pcm = await rx.record(0.45)
                require_samples(pcm, 0.45, f"{label} trim={tr}")
                st = analyze_pcm(pcm)
                err_str = "   ref"
                step_ok = True
                if prev_f is not None and prev_tr is not None:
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
            # Advance to next BW mode (key '7') and require FRESH poll_ok_seq confirming expected filter toast.
            # Mark filter_dirty BEFORE sending key '7' so even a lost ACK triggers closed-loop reconciliation.
            seq_key = rx.state_seq
            poll_key = rx.state.get("poll_ok_seq")
            filter_dirty = True
            last_filter_seq = seq_key
            last_filter_poll = int(poll_key) if poll_key is not None else None
            await require_cmd(rx, {"cmd": "key", "key": "7"}, f"key 7 after {label}")
            toast_seen = ""
            for _ in range(15):
                cur_poll = rx.state.get("poll_ok_seq")
                if cur_poll is not None and poll_key is not None and int(cur_poll) > int(poll_key):
                    t_val = str(rx.state.get("toast") or "")
                    if next_filter_toast in t_val:
                        toast_seen = t_val
                        break
                await asyncio.sleep(0.10)
            if not toast_seen:
                msg = (
                    f"Filter cycle after {label} did not confirm fresh toast {next_filter_toast!r} "
                    f"(poll_ok_seq={rx.state.get('poll_ok_seq')!r}, after={poll_key!r}, toast={rx.state.get('toast')!r})"
                )
                print(f"  FAIL: {msg}")
                failures.append(msg)
            else:
                print(f"  PASS: confirmed filter cycle -> {toast_seen}")
                if parse_if_filter(toast_seen) == orig_filter:
                    filter_dirty = False

    except (Exception, SystemExit) as exc:
        print(f"FAIL: {exc}")
        failures.append(str(exc))
    finally:
        # Always guarantee TX unkey & verified idle if THIS run ever attempted or uncertainly submitted TX!
        if tx_ctrl is not None and (tx_ctrl.keyed or tx_ctrl.uncertain_tx):
            try:
                tx_ctrl.stop_and_verify()
            except (Exception, SystemExit) as stop_exc:
                exit_alert = True
                print(
                    f"\n*** OPERATOR ALERT: TX RADIO UNKEY UNVERIFIED ({stop_exc}) — "
                    f"VERIFY {args.tx_port} IS UNKEYED IMMEDIATELY! ***",
                    file=sys.stderr,
                )
        # Attempt each RX restoration step INDEPENDENTLY so one refused restore never skips the rest!
        restore_errors: list[str] = []
        if filter_dirty:
            try:
                # Observe actual post-command filter state first (handles lost key-7 ACKs cleanly).
                cur_filter: str | None = None
                cur_poll = rx.state.get("poll_ok_seq")
                if last_filter_poll is not None and cur_poll is not None and int(cur_poll) > last_filter_poll:
                    cur_filter = parse_if_filter(str(rx.state.get("toast") or ""))
                else:
                    try:
                        st_obs = await wait_fresh_state(
                            rx, last_filter_seq, after_poll_ok=last_filter_poll, timeout_s=1.0
                        )
                        cur_filter = parse_if_filter(str(st_obs.get("toast") or ""))
                    except Exception:
                        cur_filter = None
                if cur_filter != orig_filter:
                    for _ in range(3):
                        seq_f = rx.state_seq
                        poll_f = rx.state.get("poll_ok_seq")
                        await require_cmd(rx, {"cmd": "key", "key": "7"}, "reconcile filter cycle")
                        st_f = await wait_fresh_state(
                            rx,
                            seq_f,
                            after_poll_ok=int(poll_f) if poll_f is not None else None,
                            pred=lambda s: parse_if_filter(str(s.get("toast") or "")) is not None,
                            timeout_s=2.5,
                        )
                        cur_filter = parse_if_filter(str(st_f.get("toast") or ""))
                        if cur_filter == orig_filter:
                            break
                if cur_filter != orig_filter:
                    restore_errors.append(
                        f"Restore filter verification failed: want {orig_filter}, got {cur_filter!r}"
                    )
            except (Exception, SystemExit) as exc:
                restore_errors.append(f"filter reconcile: {exc}")

        if changed_trim and orig_trim_hz is not None:
            try:
                seq_r = rx.state_seq
                poll_r = rx.state.get("poll_ok_seq")
                await require_cmd(rx, {"cmd": "sat_set", "trim_hz": orig_trim_hz}, f"restore trim_hz={orig_trim_hz}")
                st_r = await wait_fresh_state(
                    rx, seq_r, after_poll_ok=poll_r, pred=lambda s: (s.get("sat") or {}).get("trim") == orig_trim_hz, timeout_s=2.5
                )
                if (st_r.get("sat") or {}).get("trim") != orig_trim_hz:
                    restore_errors.append(
                        f"Restore trim verification failed: want {orig_trim_hz}, got {(st_r.get('sat') or {}).get('trim')!r}"
                    )
            except (Exception, SystemExit) as exc:
                restore_errors.append(str(exc))

        if changed_hd and orig_hd is not None:
            try:
                seq_r = rx.state_seq
                poll_r = rx.state.get("poll_ok_seq")
                await require_cmd(rx, {"cmd": "sat_set", "hd": orig_hd}, f"restore hd={orig_hd}")
                st_r = await wait_fresh_state(
                    rx, seq_r, after_poll_ok=poll_r, pred=lambda s: (s.get("sat") or {}).get("hd") == orig_hd, timeout_s=2.5
                )
                if (st_r.get("sat") or {}).get("hd") != orig_hd:
                    restore_errors.append(
                        f"Restore hd verification failed: want {orig_hd}, got {(st_r.get('sat') or {}).get('hd')!r}"
                    )
            except (Exception, SystemExit) as exc:
                restore_errors.append(str(exc))

        if changed_audio:
            try:
                restore_audio = False if orig_audio is None else orig_audio
                seq_r = rx.state_seq
                poll_r = rx.state.get("poll_ok_seq")
                await require_cmd(rx, {"cmd": "audio_enable", "enabled": restore_audio}, f"restore audio_enable={restore_audio}")
                if orig_audio is not None:
                    st_r = await wait_fresh_state(
                        rx,
                        seq_r,
                        after_poll_ok=poll_r,
                        pred=lambda s: "audio_enabled" in s and bool(s["audio_enabled"]) == restore_audio,
                        timeout_s=2.5,
                    )
                    if "audio_enabled" in st_r and bool(st_r["audio_enabled"]) != restore_audio:
                        restore_errors.append(
                            f"Restore audio_enabled verification failed: want {restore_audio}, got {st_r['audio_enabled']!r}"
                        )
            except (Exception, SystemExit) as exc:
                restore_errors.append(str(exc))

        for re_err in restore_errors:
            print(f"FAIL: RX restore error: {re_err}")
            failures.append(f"RX restore: {re_err}")

        try:
            tx_port.close()
        except (Exception, SystemExit) as close_exc:
            print(f"WARNING: TX port close failed: {close_exc}", file=sys.stderr)
        try:
            await rx.close()
        except (Exception, SystemExit) as close_exc:
            print(f"WARNING: RX close failed: {close_exc}", file=sys.stderr)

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
    ap.add_argument("--flea", action="store_true", help="Disabled until firmware exposes observable flea SubHz status & watchdog")
    ap.add_argument("--min-snr-db", type=float, default=30.0, help="Minimum peak-to-median-bin CW SNR in dB (default: 30.0)")
    ap.add_argument("--max-h2-db", type=float, default=-20.0, help="Maximum 2nd harmonic distortion in dB (default: -20.0)")
    ap.add_argument("--max-track-err-hz", type=int, default=35, help="Max signed step tracking error in Hz (default: 35)")
    return asyncio.run(run_bench(ap.parse_args()))


if __name__ == "__main__":
    raise SystemExit(main())
