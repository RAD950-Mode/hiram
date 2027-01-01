#!/usr/bin/env python3
"""Unit & loopback integration tests for tools/tci_server.py and hiram_remote TCI wiring."""

from __future__ import annotations

import asyncio
import json
import math
import os
import struct
import sys
import unittest
import urllib.request
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from hiram_remote import SimpleWsClient  # noqa: E402
from tci_server import (  # noqa: E402
    TCI_AUDIO_RATE,
    TCI_FMT_FLOAT32,
    TCI_RX_FRAMES,
    TCI_STREAM_RX_AUDIO,
    TCI_STREAM_TX_AUDIO,
    TCI_STREAM_TX_CHRONO,
    TCI_TX_FRAMES,
    TciRadioAdapter,
    TciRadioSnapshot,
    TciServer,
    pack_tci_header,
    parse_remote_session_url,
    state_dict_to_snapshot,
    tx_float_to_ulaw_6k,
    ulaw_decode16,
    ulaw_encode16,
)


class MockAdapter(TciRadioAdapter):
    def __init__(self, *, allow_tx: bool = True, flea_only: bool = False) -> None:
        self.snap = TciRadioSnapshot(
            freq_hz=18_100_000,
            modulation="DIGU",
            smeter_dbm=-92.0,
            allow_tx=allow_tx,
            flea_only=flea_only,
            station_name="Mock RT-950 Pro",
        )
        self.tx_mods: list[str] = []
        self.stop_tx_calls = 0
        self.tx_ulaw_chunks: list[bytes] = []
        self.cw_sent: list[str] = []
        self.cw_aborted = 0
        self.audio_wanted_history: list[bool] = []

    def get_snapshot(self) -> TciRadioSnapshot:
        return self.snap

    async def set_freq_hz(self, freq_hz: int) -> int:
        self.snap.freq_hz = freq_hz
        return freq_hz

    async def set_modulation(self, mod: str) -> str:
        self.snap.modulation = mod
        return mod

    async def set_drive_pct(self, pct: int) -> int:
        self.snap.drive_pct = pct
        return pct

    async def start_tx(self, mod: str) -> bool:
        if not (self.snap.allow_tx or self.snap.flea_only):
            return False
        self.snap.tx_active = True
        self.tx_mods.append(mod)
        return True

    async def stop_tx(self) -> None:
        self.snap.tx_active = False
        self.stop_tx_calls += 1

    async def feed_tx_ulaw(self, ulaw_bytes: bytes) -> None:
        self.tx_ulaw_chunks.append(ulaw_bytes)

    async def send_cw_macros(self, text: str) -> bool:
        self.cw_sent.append(text)
        return True

    async def stop_cw_macros(self) -> None:
        self.cw_aborted += 1

    async def set_cw_speed(self, wpm: int) -> int:
        self.snap.cw_wpm = wpm
        return wpm

    async def set_audio_wanted(self, wanted: bool) -> None:
        self.audio_wanted_history.append(wanted)


class TestTciDspAndParsing(unittest.TestCase):
    def test_ulaw_roundtrip(self) -> None:
        for val in (-30000, -12000, -2000, -300, 0, 300, 2000, 12000, 30000):
            dec = ulaw_decode16(ulaw_encode16(val))
            tol = max(128, int(abs(val) * 0.04))
            self.assertLessEqual(abs(dec - val), tol, f"val={val} dec={dec}")

    def test_tx_float_to_ulaw_6k_sine(self) -> None:
        # 1024 stereo frames at 48 kHz -> 128 samples at 6 kHz
        n_frames = 1024
        floats: list[float] = []
        for i in range(n_frames):
            v = 0.5 * math.sin(2.0 * math.pi * 1000.0 * i / 48000.0)
            floats.extend((v, v))
        ulaw = tx_float_to_ulaw_6k(floats, sample_rate=48000, channels=2)
        self.assertEqual(len(ulaw), 128)
        decoded = [ulaw_decode16(b) for b in ulaw]
        peak = max(abs(x) for x in decoded)
        self.assertGreater(peak, 12000)
        self.assertLess(peak, 20000)

    def test_parse_remote_session_url(self) -> None:
        base, sid, inv = parse_remote_session_url(
            "https://hiramfirmware.org/remote/d624ef38-2809-4d9f-9b57-2a03a16c1a0e#invite=abcdef1234"
        )
        self.assertEqual(base, "https://hiramfirmware.org")
        self.assertEqual(sid, "d624ef38-2809-4d9f-9b57-2a03a16c1a0e")
        self.assertEqual(inv, "abcdef1234")

        base2, sid2, inv2 = parse_remote_session_url("abcd-1234", "https://example.org/")
        self.assertEqual((base2, sid2, inv2), ("https://example.org", "abcd-1234", ""))

    def test_state_dict_to_snapshot(self) -> None:
        st = {
            "freq_hz": 28_400_000,
            "screen_id": "rtssb",
            "ssb": {"sideband": "USB", "rssi_dbm": -86, "pwr": "Mid 2.5W"},
        }
        snap = state_dict_to_snapshot(st, preferred_mod="DIGU", allow_tx=True)
        self.assertEqual(snap.freq_hz, 28_400_000)
        self.assertEqual(snap.modulation, "DIGU")
        self.assertEqual(snap.smeter_dbm, -86.0)
        self.assertEqual(snap.drive_pct, 50)


class TestTciServerLoopback(unittest.IsolatedAsyncioTestCase):
    async def test_handshake_cat_audio_and_tx_lifecycle(self) -> None:
        adapter = MockAdapter(allow_tx=True)
        srv = TciServer(adapter, host="127.0.0.1", port=0, log_fn=lambda _: None)
        await srv.start()
        try:
            # 1. Plain HTTP GET returns JSON diagnostics
            resp = await asyncio.to_thread(
                lambda: json.loads(urllib.request.urlopen(f"http://127.0.0.1:{srv.port}/", timeout=3).read().decode())
            )
            self.assertEqual(resp["protocol"], "TCI 1.9")

            # 2. WebSocket client connects and receives full TCI 1.9 handshake ending in ready;
            ws = await SimpleWsClient.connect(f"ws://127.0.0.1:{srv.port}/")
            handshake: list[str] = []
            for _ in range(40):
                msg = await asyncio.wait_for(ws.recv(), timeout=2.0)
                self.assertIsInstance(msg, str)
                handshake.append(msg)
                if msg == "ready;":
                    break
            self.assertIn("protocol:Hiram,1.9;", handshake)
            self.assertIn("receive_only:false;", handshake)
            self.assertIn("vfo:0,0,18100000;", handshake)
            self.assertEqual(handshake[-1], "ready;")

            # 3. CAT VFO, Modulation, Drive, CW Macros
            await ws.send_text("vfo:0,0,28400000;")
            got = [await asyncio.wait_for(ws.recv(), timeout=2.0), await asyncio.wait_for(ws.recv(), timeout=2.0)]
            self.assertIn("dds:0,28400000;", got)
            self.assertIn("vfo:0,0,28400000;", got)
            self.assertEqual(adapter.snap.freq_hz, 28_400_000)

            await ws.send_text("modulation:0,USB;")
            self.assertEqual(await asyncio.wait_for(ws.recv(), timeout=2.0), "modulation:0,USB;")
            self.assertEqual(adapter.snap.modulation, "USB")

            await ws.send_text("cw_macros_speed:24;")
            self.assertEqual(await asyncio.wait_for(ws.recv(), timeout=2.0), "cw_macros_speed:24;")
            await ws.send_text("cw_macros:0,CQ DE NQ6N;")
            await asyncio.sleep(0.05)
            self.assertEqual(adapter.cw_sent, ["CQ DE NQ6N"])

            # 4. RX Audio stream (12 kHz PCM -> 48 kHz stereo float32 TCI RX_AUDIO_STREAM)
            await ws.send_text("audio_start:0;")
            self.assertEqual(await asyncio.wait_for(ws.recv(), timeout=2.0), "audio_start:0;")
            self.assertTrue(adapter.audio_wanted_history[-1])

            pcm_12k = [int(16000 * math.sin(2.0 * math.pi * 1000.0 * i / 12000.0)) for i in range(256)]
            await srv.push_rx_pcm_12k(pcm_12k)
            bin_pkt = await asyncio.wait_for(ws.recv(), timeout=2.0)
            self.assertIsInstance(bin_pkt, bytes)
            hdr = struct.unpack_from("<16I", bin_pkt, 0)
            self.assertEqual(hdr[1], TCI_AUDIO_RATE)
            self.assertEqual(hdr[2], TCI_FMT_FLOAT32)
            self.assertEqual(hdr[5], TCI_RX_FRAMES * 2)
            self.assertEqual(hdr[6], TCI_STREAM_RX_AUDIO)
            self.assertEqual(hdr[7], 2)
            self.assertEqual(len(bin_pkt), 64 + TCI_RX_FRAMES * 2 * 4)

            # 5. TX Audio + TX_CHRONO + Dead-man disconnect safety
            await ws.send_text("trx:0,true,tci;")
            saw_trx_true = False
            saw_chrono = False
            for _ in range(6):
                m = await asyncio.wait_for(ws.recv(), timeout=2.0)
                if m == "trx:0,true;":
                    saw_trx_true = True
                elif isinstance(m, bytes) and len(m) >= 64:
                    h = struct.unpack_from("<16I", m, 0)
                    if h[6] == TCI_STREAM_TX_CHRONO:
                        saw_chrono = True
                        self.assertEqual(h[5], TCI_TX_FRAMES * 2)
                if saw_trx_true and saw_chrono:
                    break
            self.assertTrue(saw_trx_true)
            self.assertTrue(saw_chrono)

            # Send a TX_AUDIO_STREAM packet back
            tx_floats = [0.4 * math.sin(2.0 * math.pi * 1200.0 * (i // 2) / 48000.0) for i in range(TCI_TX_FRAMES * 2)]
            tx_pkt = pack_tci_header(0, TCI_AUDIO_RATE, TCI_FMT_FLOAT32, len(tx_floats), TCI_STREAM_TX_AUDIO, 2) + struct.pack(
                f"<{len(tx_floats)}f", *tx_floats
            )
            await ws.send_binary(tx_pkt)
            await asyncio.sleep(0.05)
            self.assertGreaterEqual(len(adapter.tx_ulaw_chunks), 1)
            self.assertEqual(len(adapter.tx_ulaw_chunks[0]), TCI_TX_FRAMES // 8)

            # Abruptly drop socket while keyed -> dead-man must immediately unkey!
            await ws.close()
            await asyncio.sleep(0.08)
            self.assertGreaterEqual(adapter.stop_tx_calls, 1)
            self.assertFalse(adapter.snap.tx_active)
            self.assertFalse(adapter.audio_wanted_history[-1])
        finally:
            await srv.stop()

    async def test_rx_only_blocks_trx(self) -> None:
        adapter = MockAdapter(allow_tx=False, flea_only=False)
        srv = TciServer(adapter, host="127.0.0.1", port=0, log_fn=lambda _: None)
        await srv.start()
        try:
            ws = await SimpleWsClient.connect(f"ws://127.0.0.1:{srv.port}/")
            saw_rx_only = False
            for _ in range(40):
                msg = await asyncio.wait_for(ws.recv(), timeout=2.0)
                if msg == "receive_only:true;":
                    saw_rx_only = True
                if msg == "ready;":
                    break
            self.assertTrue(saw_rx_only)
            await ws.send_text("trx:0,true,tci;")
            reply = await asyncio.wait_for(ws.recv(), timeout=2.0)
            self.assertEqual(reply, "trx:0,false;")
            self.assertEqual(adapter.tx_mods, [])
            await ws.close()
        finally:
            await srv.stop()


if __name__ == "__main__":
    unittest.main()
