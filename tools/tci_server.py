#!/usr/bin/env python3
"""
Hiram TCI 1.9 WebSocket Transceiver Server & Remote-to-Local TCI Bridge.

Zero-dependency stdlib-only TCI 1.9 server that exposes any Hiram RT-950 Pro
(locally via `hiram_remote.py --tci-port 50001` OR remotely via
`hiram_remote.py --tci-relay <session-url> --pin <pin>`) as a standard TCI 1.9
transceiver (`ws://<host>:50001`) compatible with WSJT-X Improved, JTDX,
RUMlogNG, Log4OM, SDC, VarAC, FreeDV, etc.

Binary TCI 1.9 stream header (64 bytes = 16 x uint32_le):
  [0] receiver   (0)
  [1] sampleRate (48000)
  [2] format     (3 = float32)
  [3] codec      (0 = raw PCM)
  [4] crc        (0)
  [5] length     (number of float32 values, e.g. 1024 for 512 stereo frames)
  [6] type       (0=IQ, 1=RX_AUDIO, 2=TX_AUDIO, 3=TX_CHRONO)
  [7] channels   (2 = stereo L+R)
  [8..15]        (0)
"""

from __future__ import annotations

import array
import asyncio
import base64
import hashlib
import json
import math
import socket
import struct
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from typing import Any, Awaitable, Callable

WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"

TCI_AUDIO_RATE = 48000
TCI_RX_FRAMES = 512          # 512 stereo frames = 1024 float32s = 10.67 ms per packet
TCI_TX_FRAMES = 1024         # 1024 stereo frames = 2048 float32s = 21.33 ms per TX_CHRONO
TCI_FMT_FLOAT32 = 3
TCI_STREAM_IQ = 0
TCI_STREAM_RX_AUDIO = 1
TCI_STREAM_TX_AUDIO = 2
TCI_STREAM_TX_CHRONO = 3

AUDIO_FRAME_TYPE = 0x02
VOICE_TX_FRAME_TYPE = 0x03

SUPPORTED_MODS = ("USB", "LSB", "CW", "DIGU", "DIGL", "FM", "AM")


# ---------------------------------------------------------------------------
# Fast ITU-T G.711 u-law encoder (exact inverse of firmware rxaudio::ulaw_decode)
# ---------------------------------------------------------------------------

def ulaw_encode16(sample: int) -> int:
    """Encode a signed 16-bit PCM sample to ITU-T G.711 u-law byte."""
    s = max(-32768, min(32767, int(sample)))
    sign = 0
    if s < 0:
        sign = 0x80
        s = -s
    if s > 32635:
        s = 32635
    s += 0x84
    exp = 7
    mask = 0x4000
    while exp > 0 and (s & mask) == 0:
        exp -= 1
        mask >>= 1
    mant = (s >> (exp + 3)) & 0x0F
    return (~(sign | (exp << 4) | mant)) & 0xFF


def ulaw_decode16(u: int) -> int:
    """Decode ITU-T G.711 u-law byte to signed 16-bit PCM (for round-trip tests)."""
    u = (~int(u)) & 0xFF
    sign = u & 0x80
    exp = (u >> 4) & 0x07
    mant = u & 0x0F
    t = ((mant << 3) + 0x84) << exp
    t -= 0x84
    return -t if sign else t


# 4096-entry LUT over top 12 bits of signed int16 -> fast ~10x speedup for real-time TX audio
_ULAW_LUT = bytes(ulaw_encode16((i - 2048) << 4) for i in range(4096))


def tx_float_to_ulaw_6k(
    floats: tuple[float, ...] | list[float],
    sample_rate: int = 48000,
    channels: int = 2,
    gain: float = 1.0,
) -> bytes:
    """Downsample interleaved float32 TX audio (e.g. 48 kHz stereo) to 6 kHz G.711 u-law."""
    ch = max(1, int(channels))
    n_frames = len(floats) // ch
    if n_frames <= 0:
        return b""
    decim = max(1, int(round(max(6000, int(sample_rate)) / 6000.0)))
    out = bytearray()
    scale = (32767.0 * gain) / float(decim)
    lut = _ULAW_LUT
    for i in range(0, n_frames - decim + 1, decim):
        acc = 0.0
        base = i * ch
        if ch >= 2:
            for j in range(decim):
                idx = base + j * ch
                # Use average of L+R if both populated, else whichever channel carries signal
                l_v = floats[idx]
                r_v = floats[idx + 1]
                acc += 0.5 * (l_v + r_v) if (r_v != 0.0 and l_v != 0.0) else (l_v if l_v != 0.0 else r_v)
        else:
            for j in range(decim):
                acc += floats[base + j]
        s = int(acc * scale)
        if s > 32767:
            s = 32767
        elif s < -32768:
            s = -32768
        out.append(lut[(s >> 4) + 2048])
    return bytes(out)


def pack_tci_header(
    receiver: int,
    sample_rate: int,
    fmt: int,
    length: int,
    stype: int,
    channels: int = 2,
) -> bytes:
    return struct.pack(
        "<16I",
        receiver,
        sample_rate,
        fmt,
        0,  # codec
        0,  # crc
        length,
        stype,
        channels,
        0, 0, 0, 0, 0, 0, 0, 0,
    )


def guess_lan_ip() -> str:
    """Best-effort LAN IP for display in Console UI / banner."""
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect(("8.8.8.8", 80))
            ip = s.getsockname()[0]
            if ip and not ip.startswith("127."):
                return ip
    except Exception:
        pass
    try:
        hn = socket.gethostname()
        if hn:
            return hn
    except Exception:
        pass
    return "127.0.0.1"


# ---------------------------------------------------------------------------
# Pure-Python RFC 6455 WebSocket Server Connection
# ---------------------------------------------------------------------------

class _WsServerConn:
    """Minimal RFC 6455 server-side WebSocket connection over asyncio streams."""

    def __init__(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter, peer: str) -> None:
        self.reader = reader
        self.writer = writer
        self.peer = peer
        self.closed = False
        self._write_lock = asyncio.Lock()
        self.audio_on = False
        self.iq_on = False
        self.rx_sensors_on = True
        self.tx_sensors_on = False
        self.tx_owner = False

    async def send_frame(self, opcode: int, payload: bytes) -> bool:
        if self.closed:
            return False
        n = len(payload)
        hdr = bytearray([0x80 | (opcode & 0x0F)])
        if n < 126:
            hdr.append(n)
        elif n < 65536:
            hdr.append(126)
            hdr.extend(struct.pack("!H", n))
        else:
            hdr.append(127)
            hdr.extend(struct.pack("!Q", n))
        try:
            async with self._write_lock:
                if self.closed:
                    return False
                # Avoid unbounded buffering on slow audio consumers
                transport = self.writer.transport
                if opcode == 0x2 and transport is not None and transport.get_write_buffer_size() > 131072:
                    return True
                self.writer.write(bytes(hdr) + payload)
                await self.writer.drain()
            return True
        except Exception:
            self.closed = True
            return False

    async def send_text(self, text: str) -> bool:
        return await self.send_frame(0x1, text.encode("utf-8"))

    async def send_binary(self, data: bytes) -> bool:
        return await self.send_frame(0x2, data)

    async def recv(self) -> tuple[int, bytes] | None:
        frag_op: int | None = None
        frag_buf = bytearray()
        while not self.closed:
            try:
                head = await self.reader.readexactly(2)
            except (asyncio.IncompleteReadError, ConnectionError, OSError):
                self.closed = True
                return None
            b0, b1 = head[0], head[1]
            fin = bool(b0 & 0x80)
            op = b0 & 0x0F
            masked = bool(b1 & 0x80)
            length = b1 & 0x7F
            try:
                if length == 126:
                    length = struct.unpack("!H", await self.reader.readexactly(2))[0]
                elif length == 127:
                    length = struct.unpack("!Q", await self.reader.readexactly(8))[0]
                if length > 4 * 1024 * 1024:
                    self.closed = True
                    return None
                mask = await self.reader.readexactly(4) if masked else b""
                raw = await self.reader.readexactly(length) if length else b""
            except (asyncio.IncompleteReadError, ConnectionError, OSError):
                self.closed = True
                return None

            if masked and raw:
                data = bytes(b ^ mask[i & 3] for i, b in enumerate(raw))
            else:
                data = raw

            if op == 0x8:  # close
                try:
                    await self.send_frame(0x8, b"")
                except Exception:
                    pass
                self.closed = True
                return None
            if op == 0x9:  # ping -> pong
                await self.send_frame(0xA, data)
                continue
            if op == 0xA:  # pong
                continue
            if op == 0x0:  # continuation
                if frag_op is None:
                    continue
                frag_buf.extend(data)
                if fin:
                    out = (frag_op, bytes(frag_buf))
                    frag_op = None
                    frag_buf.clear()
                    return out
                continue
            if not fin:
                frag_op = op
                frag_buf = bytearray(data)
                continue
            return (op, data)
        return None

    async def close(self) -> None:
        if not self.closed:
            self.closed = True
            try:
                self.writer.close()
                await self.writer.wait_closed()
            except Exception:
                pass


# ---------------------------------------------------------------------------
# Radio State & Adapter Contract
# ---------------------------------------------------------------------------

@dataclass
class TciRadioSnapshot:
    freq_hz: int = 14_074_000
    modulation: str = "DIGU"
    smeter_dbm: float = -105.0
    tx_active: bool = False
    allow_tx: bool = False
    flea_only: bool = False
    drive_pct: int = 50
    cw_wpm: int = 20
    filter_lo: int = 100
    filter_hi: int = 3000
    station_name: str = "Radtel RT-950 Pro (Hiram)"


class TciRadioAdapter:
    """Abstract adapter bridging TciServer to either local RadioBackend or a remote Hiram session."""

    def get_snapshot(self) -> TciRadioSnapshot:
        raise NotImplementedError

    async def set_freq_hz(self, freq_hz: int) -> int:
        raise NotImplementedError

    async def set_modulation(self, mod: str) -> str:
        raise NotImplementedError

    async def set_drive_pct(self, pct: int) -> int:
        raise NotImplementedError

    async def start_tx(self, mod: str) -> bool:
        raise NotImplementedError

    async def stop_tx(self) -> None:
        raise NotImplementedError

    async def feed_tx_ulaw(self, ulaw_bytes: bytes) -> None:
        raise NotImplementedError

    async def send_cw_macros(self, text: str) -> bool:
        raise NotImplementedError

    async def stop_cw_macros(self) -> None:
        raise NotImplementedError

    async def set_cw_speed(self, wpm: int) -> int:
        raise NotImplementedError

    async def set_audio_wanted(self, wanted: bool) -> None:
        raise NotImplementedError


def state_dict_to_snapshot(
    st: dict[str, Any] | None,
    *,
    preferred_mod: str = "",
    allow_tx: bool = False,
    flea_only: bool = False,
    station_name: str = "Radtel RT-950 Pro (Hiram)",
) -> TciRadioSnapshot:
    """Convert a Hiram state dict (from local RadioBackend or remote DO relay) into TciRadioSnapshot."""
    snap = TciRadioSnapshot(
        allow_tx=allow_tx,
        flea_only=flea_only,
        station_name=station_name,
    )
    if not st:
        return snap
    freq = int(st.get("freq_hz") or 0)
    if freq >= 100_000:
        snap.freq_hz = freq

    scr = str(st.get("screen_id") or "").lower()
    ssb = st.get("ssb") or {}
    cw = st.get("cw") or {}

    # Derive TCI modulation string
    if scr == "rtcw":
        snap.modulation = "CW"
    elif scr in ("ft8", "js8", "wspr", "digi", "scatter"):
        snap.modulation = "DIGU"
    elif scr == "rtssb":
        sb = str(ssb.get("sideband") or ssb.get("sb") or "USB").upper()
        if preferred_mod in ("DIGU", "DIGL"):
            snap.modulation = "DIGL" if sb == "LSB" else "DIGU"
        else:
            snap.modulation = "LSB" if sb == "LSB" else "USB"
    elif scr in ("home", "fm", "aprs"):
        snap.modulation = "FM"
    elif preferred_mod in SUPPORTED_MODS:
        snap.modulation = preferred_mod

    # Extract S-meter / RSSI in dBm
    rssi_val: float | None = None
    for src in (ssb, cw, st):
        if isinstance(src, dict):
            for key in ("rssi_dbm", "rssi", "smeter_dbm"):
                v = src.get(key)
                if isinstance(v, (int, float)) and -150 <= v <= 10:
                    rssi_val = float(v)
                    break
        if rssi_val is not None:
            break
    if rssi_val is not None:
        snap.smeter_dbm = rssi_val

    # Extract CW WPM
    wpm = cw.get("wpm") if isinstance(cw, dict) else None
    if isinstance(wpm, (int, float)) and 5 <= wpm <= 60:
        snap.cw_wpm = int(wpm)

    # Extract power -> drive%
    pwr = ssb.get("pwr") if isinstance(ssb, dict) else None
    if isinstance(pwr, str):
        p_lo = pwr.lower()
        if "flea" in p_lo:
            snap.drive_pct = 10
        elif "mid" in p_lo or "2.5" in p_lo:
            snap.drive_pct = 50
        elif "high" in p_lo or "5w" in p_lo or "5 w" in p_lo:
            snap.drive_pct = 100
        else:
            snap.drive_pct = 25

    snap.tx_active = bool(st.get("tx_active") or st.get("voice_tx_active"))
    return snap


# ---------------------------------------------------------------------------
# TCI 1.9 WebSocket Server
# ---------------------------------------------------------------------------

class TciServer:
    """Standard TCI 1.9 WebSocket server bridging desktop TCI clients to a TciRadioAdapter."""

    def __init__(
        self,
        adapter: TciRadioAdapter,
        host: str = "0.0.0.0",
        port: int = 50001,
        log_fn: Callable[[str], None] | None = None,
    ) -> None:
        self.adapter = adapter
        self.host = host or "0.0.0.0"
        self.port = int(port)
        self._log = log_fn or (lambda msg: print(f"[{time.strftime('%H:%M:%S')}] [tci-srv] {msg}", flush=True))
        self._server: asyncio.AbstractServer | None = None
        self._clients: set[_WsServerConn] = set()
        self._running = False
        self._last_error = ""
        self._preferred_mod = "DIGU"
        self._tx_active = False
        self._tx_owner: _WsServerConn | None = None
        self._tx_chrono_task: asyncio.Task[Any] | None = None
        self._rx_accum: list[float] = []
        self._last_rx_s: float = 0.0
        self._last_broadcast_freq: int = 0
        self._last_broadcast_mod: str = ""
        self._last_broadcast_trx: bool | None = None
        self._last_smeter_ts: float = 0.0
        self._rit_on = False
        self._rit_hz = 0
        self._split_on = False
        self._mute = False
        self._volume_db = -10
        self._sql_on = False
        self._filter_lo = 100
        self._filter_hi = 3000

    @property
    def running(self) -> bool:
        return self._running and self._server is not None

    def display_url(self) -> str:
        host = self.host
        if host in ("0.0.0.0", "", "::"):
            host = guess_lan_ip()
        return f"ws://{host}:{self.port}"

    def status_dict(self) -> dict[str, Any]:
        return {
            "enabled": self.running,
            "running": self.running,
            "host": self.host,
            "port": self.port,
            "url": self.display_url() if self.running else "",
            "clients": len(self._clients),
            "audio_clients": sum(1 for c in self._clients if c.audio_on),
            "tx_active": self._tx_active,
            "error": self._last_error,
        }

    async def start(self) -> None:
        if self.running:
            return
        self._last_error = ""
        try:
            self._server = await asyncio.start_server(self._handle_tcp, self.host, self.port)
            # If port 0 was requested (e.g. unit tests), resolve assigned ephemeral port
            if self._server.sockets:
                self.port = int(self._server.sockets[0].getsockname()[1])
            self._running = True
            self._log(f"Listening on ws://{self.host}:{self.port} ({self.display_url()})")
        except Exception as exc:
            self._last_error = str(exc)[:120]
            self._running = False
            self._server = None
            raise

    async def stop(self) -> None:
        self._running = False
        if self._tx_active:
            await self._force_stop_tx()
        if self._server is not None:
            self._server.close()
            try:
                await self._server.wait_closed()
            except Exception:
                pass
            self._server = None
        conns = list(self._clients)
        self._clients.clear()
        for c in conns:
            await c.close()
        await self.adapter.set_audio_wanted(False)
        self._log("Stopped TCI 1.9 server.")

    async def _handle_tcp(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        peer_info = writer.get_extra_info("peername")
        peer = f"{peer_info[0]}:{peer_info[1]}" if peer_info else "unknown"
        try:
            req_raw = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), timeout=5.0)
        except Exception:
            try:
                writer.close()
                await writer.wait_closed()
            except Exception:
                pass
            return

        lines = req_raw.decode("latin-1", errors="ignore").split("\r\n")
        headers: dict[str, str] = {}
        for ln in lines[1:]:
            if ":" in ln:
                k, v = ln.split(":", 1)
                headers[k.strip().lower()] = v.strip()

        ws_key = headers.get("sec-websocket-key", "")
        if headers.get("upgrade", "").lower() != "websocket" or not ws_key:
            # Friendly JSON response for HTTP probes
            body = json.dumps({
                "protocol": "TCI 1.9",
                "device": self.adapter.get_snapshot().station_name,
                "status": self.status_dict(),
            }).encode("utf-8")
            resp = (
                "HTTP/1.1 200 OK\r\n"
                "Content-Type: application/json\r\n"
                f"Content-Length: {len(body)}\r\n"
                "Connection: close\r\n\r\n"
            ).encode("ascii") + body
            try:
                writer.write(resp)
                await writer.drain()
                writer.close()
                await writer.wait_closed()
            except Exception:
                pass
            return

        accept = base64.b64encode(hashlib.sha1((ws_key + WS_GUID).encode("ascii")).digest()).decode("ascii")
        resp = (
            "HTTP/1.1 101 Switching Protocols\r\n"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            f"Sec-WebSocket-Accept: {accept}\r\n\r\n"
        )
        writer.write(resp.encode("ascii"))
        await writer.drain()

        conn = _WsServerConn(reader, writer, peer)
        self._clients.add(conn)
        self._log(f"Client connected from {peer} (total={len(self._clients)})")
        try:
            await self._send_handshake(conn)
            while not conn.closed and self._running:
                frame = await conn.recv()
                if frame is None:
                    break
                op, payload = frame
                if op == 0x1:
                    text = payload.decode("utf-8", errors="ignore")
                    await self._handle_text(conn, text)
                elif op == 0x2:
                    await self._handle_binary(conn, payload)
        except Exception as exc:
            self._log(f"Client {peer} error: {exc}")
        finally:
            self._clients.discard(conn)
            if self._tx_owner is conn:
                self._log(f"Transmitting TCI client {peer} disconnected — halting TX!")
                await self._force_stop_tx()
            await conn.close()
            any_audio = any(c.audio_on for c in self._clients)
            if not any_audio:
                await self.adapter.set_audio_wanted(False)
            self._log(f"Client disconnected from {peer} (total={len(self._clients)})")

    async def _send_handshake(self, conn: _WsServerConn) -> None:
        snap = self.adapter.get_snapshot()
        rx_only = not (snap.allow_tx or snap.flea_only)
        mod = snap.modulation if snap.modulation in SUPPORTED_MODS else self._preferred_mod
        init_msgs = [
            "protocol:Hiram,1.9;",
            f"device:{snap.station_name};",
            f"receive_only:{'true' if rx_only else 'false'};",
            "trx_count:1;",
            "channels_count:2;",
            "vfo_limits:100000,520000000;",
            "if_limits:-24000,24000;",
            f"modulations_list:{','.join(SUPPORTED_MODS)};",
            f"iq_samplerate:{TCI_AUDIO_RATE};",
            f"audio_samplerate:{TCI_AUDIO_RATE};",
            "rx_enable:0,true;",
            f"dds:0,{snap.freq_hz};",
            f"vfo:0,0,{snap.freq_hz};",
            f"vfo:0,1,{snap.freq_hz};",
            f"modulation:0,{mod};",
            f"rx_filter_band:0,{self._filter_lo},{self._filter_hi};",
            f"rx_smeter:0,0,{int(round(snap.smeter_dbm))};",
            f"drive:0,{snap.drive_pct};",
            f"cw_macros_speed:{snap.cw_wpm};",
            f"volume:{self._volume_db};",
            f"mute:{'true' if self._mute else 'false'};",
            f"rx_mute:0,{'true' if self._mute else 'false'};",
            f"sql_enable:0,{'true' if self._sql_on else 'false'};",
            f"rit_enable:0,{'true' if self._rit_on else 'false'};",
            f"rit_offset:0,{self._rit_hz};",
            f"split_enable:0,{'true' if self._split_on else 'false'};",
            f"tx_enable:0,{'false' if rx_only else 'true'};",
            f"trx:0,{'true' if self._tx_active else 'false'};",
            "start;",
            "ready;",
        ]
        # Send each TCI command as its own text frame (matches ExpertSDR / WSJT-X parser)
        for m in init_msgs:
            if not await conn.send_text(m):
                break

    async def broadcast_text(self, msg: str, exclude: _WsServerConn | None = None) -> None:
        if not self._clients:
            return
        dead: list[_WsServerConn] = []
        for c in list(self._clients):
            if c is exclude:
                continue
            ok = await c.send_text(msg)
            if not ok:
                dead.append(c)
        for c in dead:
            self._clients.discard(c)

    async def notify_state(self, snap: TciRadioSnapshot) -> None:
        """Push updated frequency, modulation, TX state, and periodic S-meter to connected TCI clients."""
        if not self._clients:
            return
        if snap.freq_hz >= 100_000 and snap.freq_hz != self._last_broadcast_freq:
            self._last_broadcast_freq = snap.freq_hz
            await self.broadcast_text(f"dds:0,{snap.freq_hz};")
            await self.broadcast_text(f"vfo:0,0,{snap.freq_hz};")
        mod = snap.modulation if snap.modulation in SUPPORTED_MODS else self._preferred_mod
        if mod and mod != self._last_broadcast_mod:
            self._last_broadcast_mod = mod
            await self.broadcast_text(f"modulation:0,{mod};")
        tx_now = self._tx_active or snap.tx_active
        if self._last_broadcast_trx is None or tx_now != self._last_broadcast_trx:
            self._last_broadcast_trx = tx_now
            await self.broadcast_text(f"trx:0,{'true' if tx_now else 'false'};")
        now = time.monotonic()
        if now - self._last_smeter_ts >= 0.25:
            self._last_smeter_ts = now
            dbm = int(round(snap.smeter_dbm))
            for c in list(self._clients):
                if c.rx_sensors_on:
                    await c.send_text(f"rx_smeter:0,0,{dbm};")

    async def push_rx_pcm_12k(self, samples_i16: list[int] | tuple[int, ...]) -> None:
        """Upsample 12 kHz int16 mono PCM to 48 kHz stereo float32 and broadcast TCI RX_AUDIO_STREAM."""
        if not samples_i16 or not self._clients:
            return
        targets = [c for c in self._clients if c.audio_on and not c.closed]
        if not targets:
            return
        # 4x linear interpolation 12 kHz -> 48 kHz mono float32
        inv = 1.0 / 32768.0
        prev = self._last_rx_s
        acc = self._rx_accum
        for raw in samples_i16:
            cur = raw * inv
            d = cur - prev
            acc.append(prev + 0.25 * d)
            acc.append(prev + 0.50 * d)
            acc.append(prev + 0.75 * d)
            acc.append(cur)
            prev = cur
        self._last_rx_s = prev

        # Emit 512 stereo frames (= 1024 float32s = 4096 bytes + 64-byte header)
        while len(acc) >= TCI_RX_FRAMES:
            chunk = acc[:TCI_RX_FRAMES]
            del acc[:TCI_RX_FRAMES]
            stereo = array.array("f", [0.0] * (TCI_RX_FRAMES * 2))
            for i, v in enumerate(chunk):
                stereo[2 * i] = v
                stereo[2 * i + 1] = v
            if sys.byteorder != "little":
                stereo.byteswap()
            pkt = pack_tci_header(0, TCI_AUDIO_RATE, TCI_FMT_FLOAT32, TCI_RX_FRAMES * 2, TCI_STREAM_RX_AUDIO, 2) + stereo.tobytes()
            for c in targets:
                await c.send_binary(pkt)

    async def _handle_text(self, conn: _WsServerConn, raw_text: str) -> None:
        for stmt in raw_text.split(";"):
            stmt = stmt.strip()
            if not stmt:
                continue
            if ":" in stmt:
                name, rest = stmt.split(":", 1)
                args = [p.strip() for p in rest.split(",")]
            else:
                name, args = stmt, []
            cmd = name.strip().lower()
            await self._dispatch_tci_cmd(conn, cmd, args)

    async def _dispatch_tci_cmd(self, conn: _WsServerConn, cmd: str, args: list[str]) -> None:
        snap = self.adapter.get_snapshot()

        if cmd == "start":
            await conn.send_text("start;")
            return
        if cmd == "stop":
            if self._tx_owner is conn:
                await self._force_stop_tx()
            await conn.send_text("stop;")
            return

        if cmd == "vfo":
            # vfo:rx,sub[,hz];
            rx = int(args[0]) if len(args) >= 1 and args[0].isdigit() else 0
            sub = int(args[1]) if len(args) >= 2 and args[1].isdigit() else 0
            if len(args) >= 3 and args[2]:
                try:
                    hz = int(float(args[2]))
                except ValueError:
                    return
                if rx == 0 and sub == 0 and 100_000 <= hz <= 520_000_000:
                    actual = await self.adapter.set_freq_hz(hz)
                    self._last_broadcast_freq = actual
                    await self.broadcast_text(f"dds:0,{actual};")
                    await self.broadcast_text(f"vfo:0,0,{actual};")
                else:
                    await conn.send_text(f"vfo:{rx},{sub},{hz};")
            else:
                await conn.send_text(f"vfo:{rx},{sub},{snap.freq_hz};")
            return

        if cmd == "dds":
            rx = int(args[0]) if len(args) >= 1 and args[0].isdigit() else 0
            if len(args) >= 2 and args[1]:
                try:
                    hz = int(float(args[1]))
                except ValueError:
                    return
                if rx == 0 and 100_000 <= hz <= 520_000_000:
                    actual = await self.adapter.set_freq_hz(hz)
                    self._last_broadcast_freq = actual
                    await self.broadcast_text(f"dds:0,{actual};")
                    await self.broadcast_text(f"vfo:0,0,{actual};")
            else:
                await conn.send_text(f"dds:{rx},{snap.freq_hz};")
            return

        if cmd == "modulation":
            rx = int(args[0]) if len(args) >= 1 and args[0].isdigit() else 0
            if len(args) >= 2 and args[1]:
                want = args[1].upper()
                if want == "NFM":
                    want = "FM"
                if want in SUPPORTED_MODS:
                    self._preferred_mod = want
                    actual_mod = await self.adapter.set_modulation(want)
                    self._last_broadcast_mod = actual_mod
                    await self.broadcast_text(f"modulation:{rx},{actual_mod};")
            else:
                cur = snap.modulation if snap.modulation in SUPPORTED_MODS else self._preferred_mod
                await conn.send_text(f"modulation:{rx},{cur};")
            return

        if cmd == "trx":
            # trx:rx[,true|false[,tci|mic]];
            rx = int(args[0]) if len(args) >= 1 and args[0].isdigit() else 0
            if len(args) >= 2 and args[1]:
                want_tx = args[1].lower() == "true"
                src = args[2].lower() if len(args) >= 3 else "tci"
                if want_tx:
                    if not (snap.allow_tx or snap.flea_only):
                        await conn.send_text(f"trx:{rx},false;")
                        return
                    mod = self._preferred_mod or snap.modulation or "DIGU"
                    ok = await self.adapter.start_tx(mod)
                    if ok:
                        self._tx_active = True
                        self._tx_owner = conn
                        self._last_broadcast_trx = True
                        await self.broadcast_text(f"trx:{rx},true;")
                        if src != "mic":
                            self._start_tx_chrono(conn)
                    else:
                        await conn.send_text(f"trx:{rx},false;")
                else:
                    await self._force_stop_tx()
            else:
                await conn.send_text(f"trx:{rx},{'true' if self._tx_active else 'false'};")
            return

        if cmd == "audio_start":
            conn.audio_on = True
            await self.adapter.set_audio_wanted(True)
            await conn.send_text("audio_start:0;")
            return

        if cmd == "audio_stop":
            conn.audio_on = False
            if not any(c.audio_on for c in self._clients):
                await self.adapter.set_audio_wanted(False)
            await conn.send_text("audio_stop:0;")
            return

        if cmd == "iq_start":
            conn.iq_on = True
            await conn.send_text("iq_start:0;")
            return

        if cmd == "iq_stop":
            conn.iq_on = False
            await conn.send_text("iq_stop:0;")
            return

        if cmd == "rx_smeter":
            await conn.send_text(f"rx_smeter:0,0,{int(round(snap.smeter_dbm))};")
            return

        if cmd == "rx_sensors_enable":
            if args:
                conn.rx_sensors_on = args[0].lower() == "true"
            await conn.send_text(f"rx_sensors_enable:{'true' if conn.rx_sensors_on else 'false'};")
            return

        if cmd == "tx_sensors_enable":
            if args:
                conn.tx_sensors_on = args[0].lower() == "true"
            await conn.send_text(f"tx_sensors_enable:{'true' if conn.tx_sensors_on else 'false'};")
            return

        if cmd == "drive":
            # drive:rx[,pct]; or drive:pct;
            if len(args) >= 2 and args[1]:
                try:
                    pct = max(0, min(100, int(float(args[1]))))
                    actual = await self.adapter.set_drive_pct(pct)
                    await self.broadcast_text(f"drive:0,{actual};")
                except ValueError:
                    pass
            elif len(args) == 1 and args[0]:
                try:
                    val = int(float(args[0]))
                    if val > 1:
                        actual = await self.adapter.set_drive_pct(max(0, min(100, val)))
                        await self.broadcast_text(f"drive:0,{actual};")
                    else:
                        await conn.send_text(f"drive:0,{snap.drive_pct};")
                except ValueError:
                    pass
            else:
                await conn.send_text(f"drive:0,{snap.drive_pct};")
            return

        if cmd == "cw_macros":
            # cw_macros:rx,<text>;
            text = ",".join(args[1:]).strip() if len(args) >= 2 else ""
            if text and (snap.allow_tx or snap.flea_only):
                await self.adapter.send_cw_macros(text)
            return

        if cmd == "cw_macros_stop":
            await self.adapter.stop_cw_macros()
            return

        if cmd == "cw_macros_speed":
            if args and args[0]:
                try:
                    wpm = max(5, min(60, int(float(args[0]))))
                    actual = await self.adapter.set_cw_speed(wpm)
                    await self.broadcast_text(f"cw_macros_speed:{actual};")
                except ValueError:
                    pass
            else:
                await conn.send_text(f"cw_macros_speed:{snap.cw_wpm};")
            return

        if cmd == "rx_filter_band":
            if len(args) >= 3:
                try:
                    self._filter_lo = int(float(args[1]))
                    self._filter_hi = int(float(args[2]))
                except ValueError:
                    pass
            await conn.send_text(f"rx_filter_band:0,{self._filter_lo},{self._filter_hi};")
            return

        if cmd == "mute" or cmd == "rx_mute":
            val_s = args[-1].lower() if args else ""
            if val_s in ("true", "false"):
                self._mute = val_s == "true"
            await conn.send_text(f"{cmd}:{'0,' if cmd == 'rx_mute' else ''}{'true' if self._mute else 'false'};")
            return

        if cmd == "volume":
            if args and args[0]:
                try:
                    self._volume_db = max(-60, min(0, int(float(args[0]))))
                except ValueError:
                    pass
            await conn.send_text(f"volume:{self._volume_db};")
            return

        if cmd == "sql_enable":
            if len(args) >= 2 and args[1].lower() in ("true", "false"):
                self._sql_on = args[1].lower() == "true"
            await conn.send_text(f"sql_enable:0,{'true' if self._sql_on else 'false'};")
            return

        if cmd == "rit_enable":
            if len(args) >= 2 and args[1].lower() in ("true", "false"):
                self._rit_on = args[1].lower() == "true"
            await conn.send_text(f"rit_enable:0,{'true' if self._rit_on else 'false'};")
            return

        if cmd == "rit_offset":
            if len(args) >= 2:
                try:
                    self._rit_hz = int(float(args[1]))
                except ValueError:
                    pass
            await conn.send_text(f"rit_offset:0,{self._rit_hz};")
            return

        if cmd == "split_enable":
            if len(args) >= 2 and args[1].lower() in ("true", "false"):
                self._split_on = args[1].lower() == "true"
            await conn.send_text(f"split_enable:0,{'true' if self._split_on else 'false'};")
            return

        if cmd == "rx_enable":
            await conn.send_text("rx_enable:0,true;")
            return

        if cmd == "tx_enable":
            rx_only = not (snap.allow_tx or snap.flea_only)
            await conn.send_text(f"tx_enable:0,{'false' if rx_only else 'true'};")
            return

        if cmd == "audio_samplerate":
            await conn.send_text(f"audio_samplerate:{TCI_AUDIO_RATE};")
            return

        if cmd == "iq_samplerate":
            await conn.send_text(f"iq_samplerate:{TCI_AUDIO_RATE};")
            return

    def _start_tx_chrono(self, conn: _WsServerConn) -> None:
        if self._tx_chrono_task is not None and not self._tx_chrono_task.done():
            self._tx_chrono_task.cancel()

        async def _pacer() -> None:
            interval = TCI_TX_FRAMES / float(TCI_AUDIO_RATE)  # 21.333 ms
            chrono_pkt = pack_tci_header(0, TCI_AUDIO_RATE, TCI_FMT_FLOAT32, TCI_TX_FRAMES * 2, TCI_STREAM_TX_CHRONO, 2)
            # Send 2 initial pre-fill chrono requests so client buffers TX audio ahead of PA key-up
            for _ in range(2):
                if not self._tx_active or conn.closed:
                    return
                await conn.send_binary(chrono_pkt)
            next_t = time.monotonic() + interval
            while self._tx_active and self._tx_owner is conn and not conn.closed and self._running:
                now = time.monotonic()
                if next_t > now:
                    await asyncio.sleep(next_t - now)
                if not self._tx_active or self._tx_owner is not conn or conn.closed:
                    break
                if not await conn.send_binary(chrono_pkt):
                    break
                next_t += interval

        self._tx_chrono_task = asyncio.create_task(_pacer())

    async def _force_stop_tx(self) -> None:
        self._tx_active = False
        self._tx_owner = None
        if self._tx_chrono_task is not None and not self._tx_chrono_task.done():
            self._tx_chrono_task.cancel()
        self._tx_chrono_task = None
        try:
            await self.adapter.stop_tx()
        except Exception:
            pass
        self._last_broadcast_trx = False
        await self.broadcast_text("trx:0,false;")

    async def _handle_binary(self, conn: _WsServerConn, data: bytes) -> None:
        if len(data) < 68 or not self._tx_active or self._tx_owner is not conn:
            return
        hdr = struct.unpack_from("<16I", data, 0)
        srate = hdr[1] or TCI_AUDIO_RATE
        fmt = hdr[2]
        n_floats = hdr[5]
        stype = hdr[6]
        chans = max(1, hdr[7])
        if stype != TCI_STREAM_TX_AUDIO or fmt != TCI_FMT_FLOAT32 or n_floats <= 0:
            return
        avail = (len(data) - 64) // 4
        n_use = min(n_floats, avail)
        if n_use <= 0:
            return
        floats = struct.unpack_from(f"<{n_use}f", data, 64)
        ulaw = tx_float_to_ulaw_6k(floats, sample_rate=srate, channels=chans)
        if ulaw:
            await self.adapter.feed_tx_ulaw(ulaw)


# ---------------------------------------------------------------------------
# Adapter 1: Local RadioBackend (inside hiram_remote.py)
# ---------------------------------------------------------------------------

class LocalRadioTciAdapter(TciRadioAdapter):
    """Bridges TciServer directly to hiram_remote.RadioBackend."""

    def __init__(self, backend: Any) -> None:
        self.backend = backend
        self._preferred_mod = "DIGU"
        self._drive_pct = 50
        self._power_idx = 0  # 0=Low(1W), 1=Mid(2.5W), 2=High(5W)

    def get_snapshot(self) -> TciRadioSnapshot:
        snap = state_dict_to_snapshot(
            self.backend.last_state,
            preferred_mod=self._preferred_mod,
            allow_tx=bool(self.backend.allow_tx),
            flea_only=bool(self.backend.flea_only),
            station_name=f"{self.backend.station_name} (RT-950 Pro)",
        )
        snap.drive_pct = self._drive_pct
        snap.tx_active = bool(self.backend.voice_tx_active)
        return snap

    async def set_freq_hz(self, freq_hz: int) -> int:
        # Ensure radio is on an SSB/CW screen that supports direct tune if currently on Hub
        st = self.backend.last_state or {}
        scr = str(st.get("screen_id") or "").lower()
        if scr not in ("rtssb", "rtcw"):
            target_mode = "cw" if self._preferred_mod == "CW" else "ssb"
            await asyncio.to_thread(self.backend.execute_cmd, {"cmd": "switch_mode", "mode": target_mode})
        ack = await asyncio.to_thread(self.backend.execute_cmd, {"cmd": "tune", "freq_hz": int(freq_hz)})
        actual = int(ack.get("freq_hz") or freq_hz) if isinstance(ack, dict) else int(freq_hz)
        return actual

    async def set_modulation(self, mod: str) -> str:
        m = mod.upper()
        self._preferred_mod = m
        if m == "CW":
            await asyncio.to_thread(self.backend.execute_cmd, {"cmd": "switch_mode", "mode": "cw"})
            return "CW"
        if m == "FM":
            await asyncio.to_thread(self.backend.execute_cmd, {"cmd": "switch_mode", "mode": "hub"})
            return "FM"
        # USB, LSB, DIGU, DIGL, AM -> RTSSB screen + sideband
        st = self.backend.last_state or {}
        if str(st.get("screen_id") or "").lower() != "rtssb":
            await asyncio.to_thread(self.backend.execute_cmd, {"cmd": "switch_mode", "mode": "ssb"})
        sb = "LSB" if m in ("LSB", "DIGL") else "USB"
        await asyncio.to_thread(self.backend.execute_cmd, {"cmd": "ssb_set", "sideband": sb})
        return m

    async def set_drive_pct(self, pct: int) -> int:
        p = max(0, min(100, int(pct)))
        self._drive_pct = p
        if self.backend.flea_only:
            self._power_idx = 0
        elif p >= 75:
            self._power_idx = 2
        elif p >= 40:
            self._power_idx = 1
        else:
            self._power_idx = 0
        return p

    async def start_tx(self, mod: str) -> bool:
        if not (self.backend.allow_tx or self.backend.flea_only):
            return False
        m = (mod or self._preferred_mod).upper()
        cessb = m in ("USB", "LSB")  # Disable CESSB speech clipping for DIGU/DIGL waveforms!
        ack = await asyncio.to_thread(
            self.backend.execute_cmd,
            {
                "cmd": "voice_tx_start",
                "power": self._power_idx,
                "cessb": cessb,
                "flea": bool(self.backend.flea_only),
            },
        )
        return bool(isinstance(ack, dict) and ack.get("ok"))

    async def stop_tx(self) -> None:
        await asyncio.to_thread(self.backend.execute_cmd, {"cmd": "voice_tx_stop"})

    async def feed_tx_ulaw(self, ulaw_bytes: bytes) -> None:
        self.backend.enqueue_voice_tx(ulaw_bytes)

    async def send_cw_macros(self, text: str) -> bool:
        ack = await asyncio.to_thread(self.backend.execute_cmd, {"cmd": "cw_send", "text": text})
        return bool(isinstance(ack, dict) and ack.get("ok"))

    async def stop_cw_macros(self) -> None:
        await asyncio.to_thread(self.backend.execute_cmd, {"cmd": "halt_tx"})

    async def set_cw_speed(self, wpm: int) -> int:
        w = max(5, min(60, int(wpm)))
        await asyncio.to_thread(self.backend.execute_cmd, {"cmd": "cw_set", "wpm": w})
        return w

    async def set_audio_wanted(self, wanted: bool) -> None:
        self.backend.tci_audio_clients_active = bool(wanted)


# ---------------------------------------------------------------------------
# Adapter 2: Remote Session Relay (--tci-relay <url> --pin <pin>)
# ---------------------------------------------------------------------------

def parse_remote_session_url(raw: str, default_base: str = "https://hiramfirmware.org") -> tuple[str, str, str]:
    """Parse a Hiram remote URL or bare UUID into (base_url, session_id, invite_token)."""
    s = raw.strip()
    invite = ""
    if "#invite=" in s:
        s, frag = s.split("#", 1)
        qs = urllib.parse.parse_qs(frag)
        invite = (qs.get("invite") or [""])[0].strip()
    if "://" in s:
        u = urllib.parse.urlparse(s)
        base = f"{u.scheme}://{u.netloc}"
        parts = [p for p in u.path.split("/") if p]
        if len(parts) >= 2 and parts[0] in ("remote", "console"):
            return base, parts[1], invite
        if parts:
            return base, parts[-1], invite
        raise ValueError(f"Could not extract session UUID from URL: {raw}")
    return default_base.rstrip("/"), s.strip("/"), invite


class RemoteRelayTciAdapter(TciRadioAdapter):
    """Connects as a client to any Hiram remote session (CLI or Browser USB Host) and exposes it via TCI 1.9."""

    def __init__(
        self,
        remote_target: str,
        pin: str = "",
        base_url: str = "https://hiramfirmware.org",
        ws_client_cls: Any = None,
        ssl_ctx_fn: Callable[[], Any] | None = None,
    ) -> None:
        self.base_url, self.session_id, self.invite = parse_remote_session_url(remote_target, base_url)
        self.pin = pin.strip()
        self._ws_client_cls = ws_client_cls
        self._ssl_ctx_fn = ssl_ctx_fn
        self._ws: Any = None
        self._tci_server: TciServer | None = None
        self._last_state: dict[str, Any] = {}
        self._allow_tx = False
        self._flea_only = False
        self._station_name = f"Remote RT-950 ({self.session_id[:8]})"
        self._preferred_mod = "DIGU"
        self._drive_pct = 50
        self._power_idx = 0
        self._audio_wanted = False
        self._tx_active = False

    def attach_server(self, srv: TciServer) -> None:
        self._tci_server = srv

    def _authenticate_sync(self) -> tuple[str, dict[str, Any]]:
        auth_url = f"{self.base_url}/api/remote/{self.session_id}/auth"
        body = {"invite": self.invite} if self.invite else {"pin": self.pin}
        req = urllib.request.Request(
            auth_url,
            data=json.dumps(body).encode("utf-8"),
            headers={"Content-Type": "application/json", "User-Agent": "Hiram-TCI-Relay/1.0"},
            method="POST",
        )
        ctx = self._ssl_ctx_fn() if self._ssl_ctx_fn else None
        try:
            with urllib.request.urlopen(req, timeout=12, context=ctx) as resp:
                data = json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as e:
            err_txt = e.read().decode("utf-8", errors="ignore")
            raise RuntimeError(f"Auth HTTP {e.code}: {err_txt}") from e
        if not data.get("ok") or not data.get("token"):
            raise RuntimeError(f"Auth failed: {data.get('error') or data}")
        return str(data["token"]), data

    async def _send_cmd(self, payload: dict[str, Any]) -> bool:
        ws = self._ws
        if ws is None or ws.closed:
            return False
        msg = {"type": "cmd", **payload}
        try:
            await ws.send_text(json.dumps(msg))
            return True
        except Exception:
            return False

    def get_snapshot(self) -> TciRadioSnapshot:
        snap = state_dict_to_snapshot(
            self._last_state,
            preferred_mod=self._preferred_mod,
            allow_tx=self._allow_tx,
            flea_only=self._flea_only,
            station_name=self._station_name,
        )
        snap.drive_pct = self._drive_pct
        snap.tx_active = self._tx_active or snap.tx_active
        return snap

    async def set_freq_hz(self, freq_hz: int) -> int:
        scr = str(self._last_state.get("screen_id") or "").lower()
        if scr not in ("rtssb", "rtcw"):
            await self._send_cmd({"cmd": "switch_mode", "mode": "cw" if self._preferred_mod == "CW" else "ssb"})
            await asyncio.sleep(0.15)
        await self._send_cmd({"cmd": "tune", "freq_hz": int(freq_hz)})
        return int(freq_hz)

    async def set_modulation(self, mod: str) -> str:
        m = mod.upper()
        self._preferred_mod = m
        if m == "CW":
            await self._send_cmd({"cmd": "switch_mode", "mode": "cw"})
            return "CW"
        if m == "FM":
            await self._send_cmd({"cmd": "switch_mode", "mode": "hub"})
            return "FM"
        if str(self._last_state.get("screen_id") or "").lower() != "rtssb":
            await self._send_cmd({"cmd": "switch_mode", "mode": "ssb"})
            await asyncio.sleep(0.15)
        sb = "LSB" if m in ("LSB", "DIGL") else "USB"
        await self._send_cmd({"cmd": "ssb_set", "sideband": sb})
        return m

    async def set_drive_pct(self, pct: int) -> int:
        p = max(0, min(100, int(pct)))
        self._drive_pct = p
        self._power_idx = 0 if self._flea_only else (2 if p >= 75 else (1 if p >= 40 else 0))
        return p

    async def start_tx(self, mod: str) -> bool:
        if not (self._allow_tx or self._flea_only):
            return False
        m = (mod or self._preferred_mod).upper()
        cessb = m in ("USB", "LSB")
        ok = await self._send_cmd({
            "cmd": "voice_tx_start",
            "power": self._power_idx,
            "cessb": cessb,
            "flea": self._flea_only,
        })
        if ok:
            self._tx_active = True
        return ok

    async def stop_tx(self) -> None:
        self._tx_active = False
        await self._send_cmd({"cmd": "voice_tx_stop"})

    async def feed_tx_ulaw(self, ulaw_bytes: bytes) -> None:
        ws = self._ws
        if ws is None or ws.closed or not ulaw_bytes:
            return
        try:
            await ws.send_binary(bytes([VOICE_TX_FRAME_TYPE, 0]) + ulaw_bytes)
        except Exception:
            pass

    async def send_cw_macros(self, text: str) -> bool:
        return await self._send_cmd({"cmd": "cw_send", "text": text})

    async def stop_cw_macros(self) -> None:
        await self._send_cmd({"cmd": "halt_tx"})

    async def set_cw_speed(self, wpm: int) -> int:
        w = max(5, min(60, int(wpm)))
        await self._send_cmd({"cmd": "cw_set", "wpm": w})
        return w

    async def set_audio_wanted(self, wanted: bool) -> None:
        self._audio_wanted = bool(wanted)
        await self._send_cmd({"cmd": "audio_enable", "enabled": self._audio_wanted})

    async def run_forever(self, stop_evt: asyncio.Event) -> None:
        """Maintain authenticated client WebSocket to remote Hiram session and relay audio/state."""
        token = ""
        backoff = 1.5
        ws_base = self.base_url.replace("https://", "wss://", 1).replace("http://", "ws://", 1)
        while not stop_evt.is_set():
            try:
                if not token:
                    token, auth_data = await asyncio.to_thread(self._authenticate_sync)
                    # Clear single-use invite after first auth so reconnects reuse valid 24h token
                    self.invite = ""
                    st = auth_data.get("status") or {}
                    scope = str(auth_data.get("scope") or "owner")
                    self._allow_tx = bool(st.get("allow_tx")) and scope != "guest_rx"
                    self._flea_only = bool(st.get("flea_only")) and scope != "guest_rx"
                    st_name = st.get("name") or st.get("station_name")
                    if st_name:
                        self._station_name = str(st_name)
                ws_url = f"{ws_base}/api/remote/{self.session_id}/client?token={urllib.parse.quote(token)}"
                ws = await self._ws_client_cls.connect(ws_url)
                self._ws = ws
                backoff = 1.5
                print(f"[{time.strftime('%H:%M:%S')}] [tci-relay] Connected to remote session {self.session_id} ({self._station_name})", flush=True)
                if self._audio_wanted:
                    await self._send_cmd({"cmd": "audio_enable", "enabled": True})
                while not stop_evt.is_set() and not ws.closed:
                    msg = await ws.recv()
                    if msg is None:
                        break
                    if isinstance(msg, bytes):
                        if len(msg) >= 4 and msg[0] == AUDIO_FRAME_TYPE and self._tci_server is not None:
                            pcm_bytes = msg[2:]
                            n_samples = len(pcm_bytes) // 2
                            if n_samples > 0:
                                samples = struct.unpack(f"<{n_samples}h", pcm_bytes[: n_samples * 2])
                                await self._tci_server.push_rx_pcm_12k(samples)
                    elif isinstance(msg, str):
                        try:
                            data = json.loads(msg)
                        except Exception:
                            continue
                        mtype = data.get("type")
                        if mtype == "state":
                            self._last_state = data
                            if self._tci_server is not None:
                                await self._tci_server.notify_state(self.get_snapshot())
                        elif mtype == "status":
                            st_name = data.get("name") or data.get("station_name")
                            if st_name:
                                self._station_name = str(st_name)
                            if "allow_tx" in data:
                                self._allow_tx = bool(data["allow_tx"])
                            if "flea_only" in data:
                                self._flea_only = bool(data["flea_only"])
            except asyncio.CancelledError:
                raise
            except Exception as exc:
                err_s = str(exc)
                if "401" in err_s or "403" in err_s:
                    token = ""
                print(f"[{time.strftime('%H:%M:%S')}] [tci-relay] Connection error ({err_s}); retrying in {backoff:.1f}s...", file=sys.stderr, flush=True)
            finally:
                if self._ws is not None:
                    try:
                        await self._ws.close()
                    except Exception:
                        pass
                    self._ws = None
            await asyncio.sleep(backoff)
            backoff = min(15.0, backoff * 1.5)
