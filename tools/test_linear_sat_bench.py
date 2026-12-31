#!/usr/bin/env python3
"""Offline regression test suite for tools/linear_sat_bench.py and tools/ferrite_link.py.

Covers:
  - Every possible byte truncation (1..len(frame)) of an in-place SubHzTx refresh frame
    against a real uncompressed COBS+CRC16 peer, verifying clean stop delivery & idle state
  - Corrupted CRC refresh frame recovery without replaying start
  - Uncompressed TX session enforcement (`want_lz = False`, `lz is None`)
  - Non-exiting UI status query (`ask`) when radio rejects status (`status != 0`) -> exit 2 + OPERATOR ALERT
  - Host disconnect / close() exception preserving exit 2 + OPERATOR ALERT + RX restoration
  - StreamPort.write chunked writes and zero-progress OSError
  - Genuine radio poll freshness (`poll_ok_seq` & identical cached-repeat rejection)
  - Complete initial snapshot requirement, pre-send change tracking (`lost_trim_ack`),
    independent per-field restore (`restore_refused`), and preserved `audio_enabled=True`
  - Disabled automated `--flea`, invalid PA/band/offset rejection, and `None` unmeasurable H2
"""
from __future__ import annotations

import argparse
import asyncio
import contextlib
import io
import itertools
import math
import struct
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ferrite_link as fl
import linear_sat_bench as b


class SimRadioSerial:
    """Uncompressed COBS+CRC16 UART peer simulating SubHzTx key/stop and UI status."""

    def __init__(self, truncate_at: int | None = None, corrupt_byte: int | None = None):
        self.rx_buf = bytearray()
        self.tx_buf = bytearray()
        self.truncate_at = truncate_at
        self.corrupt_byte = corrupt_byte
        self.keyed = False
        self.freq = 0
        self.key_count = 0
        self.stop_count = 0
        self.ticket = 0

    def _reply(self, ty: int, seq: int, status: int = 0, payload: bytes = b"") -> None:
        body = bytes([ty | 0x80, seq & 0xFF, status]) + payload
        self.tx_buf.extend(fl.cobs_encode(body + struct.pack("<H", fl.crc16(body))) + b"\x00")

    def _ingest(self, data: bytes) -> None:
        self.rx_buf.extend(data)
        while b"\x00" in self.rx_buf:
            raw, _, rest = bytes(self.rx_buf).partition(b"\x00")
            self.rx_buf = bytearray(rest)
            if not raw:
                continue
            try:
                dec = fl.cobs_decode(raw)
            except ValueError:
                continue
            if len(dec) < 4 or dec[-2:] != struct.pack("<H", fl.crc16(dec[:-2])):
                continue
            ty, seq, payload = dec[0], dec[1], dec[2:-2]
            if ty == b.PHASED_IQ and payload == bytes([8, 1]):
                self._reply(ty, seq, 0, struct.pack("<HBB", self.ticket, 2 if self.ticket else 0, self.keyed))
            elif ty == b.PHASED_IQ and payload == bytes([8, 0, 1]):
                self.keyed = False
                self.freq = 0
                self.stop_count += 1
                self.ticket += 1
                self._reply(ty, seq, 0, struct.pack("<H", self.ticket))
            elif ty == b.PHASED_IQ and len(payload) == 10 and payload[0] == 8 and payload[-1] == 1:
                _, self.freq, _, _, _, _ = struct.unpack("<BIBBBB", payload[:-1])
                self.keyed = True
                self.key_count += 1
                self.ticket += 1
                self._reply(ty, seq, 0, struct.pack("<H", self.ticket))
            elif ty == fl.UI and payload == bytes([2]):
                st = b"st scr=Home keyed=A" if self.keyed else b"st scr=Home keyed=-"
                self._reply(ty, seq, 0, st)

    def write(self, buf: bytes | memoryview) -> int:
        raw = bytes(buf)
        if self.truncate_at is not None:
            k = self.truncate_at
            self.truncate_at = None
            chunk = raw[:k]
            if self.corrupt_byte is not None and len(chunk) > self.corrupt_byte:
                ba = bytearray(chunk)
                ba[self.corrupt_byte] ^= 0x01
                chunk = bytes(ba)
            self._ingest(chunk)
            raise OSError(f"injected serial truncation at byte {k}")
        if self.corrupt_byte is not None:
            idx = self.corrupt_byte
            self.corrupt_byte = None
            ba = bytearray(raw)
            if idx < len(ba) - 1:
                ba[idx] ^= 0x01
            self._ingest(bytes(ba))
            return len(raw)
        self._ingest(raw)
        return len(raw)

    def read(self, n: int) -> bytes:
        out = bytes(self.tx_buf[:n])
        del self.tx_buf[:n]
        return out

    @property
    def in_waiting(self) -> int:
        return len(self.tx_buf)


def test_streamport_write_bounds() -> None:
    class FakeSer:
        def __init__(self, steps: list[int]):
            self.steps = list(steps)
            self.written = bytearray()

        def write(self, data: memoryview) -> int:
            n = self.steps.pop(0)
            self.written.extend(data[:n])
            return n

    sp = fl.StreamPort.__new__(fl.StreamPort)
    sp.sock = None
    sp.ser = FakeSer([2, 3, 5])
    sp.write(b"0123456789")
    assert bytes(sp.ser.written) == b"0123456789"

    sp.ser = FakeSer([2, 0])
    try:
        sp.write(b"0123456789")
        raise AssertionError("Expected OSError on zero-progress serial write")
    except OSError:
        pass


def test_refresh_truncation_and_corruption_recovery() -> None:
    probe_body = bytes([b.PHASED_IQ, 2]) + struct.pack("<BIBBBBB", 8, 435_850_000, 0, 0, 0, 1, 1)
    full_frame = fl.cobs_encode(probe_body + struct.pack("<H", fl.crc16(probe_body))) + b"\x00"
    frame_len = len(full_frame)

    with patch.object(b.time, "sleep", lambda _: None):
        for k in range(1, frame_len + 1):
            ser = SimRadioSerial()
            with patch.dict(sys.modules, {"serial": SimpleNamespace(Serial=lambda *a, **kw: ser)}):
                port = fl.StreamPort("mock")
            lk = fl.Link(port)
            lk.want_lz = False
            assert lk.lz is None
            ctrl = b.TxController(lk, 435_850_000, 0, False)
            ctrl.verify_idle("pre")
            ctrl.key(435_850_000)
            assert ser.keyed
            ser.truncate_at = k
            try:
                ctrl.key(435_850_000)
                raise AssertionError(f"Expected OSError for truncation k={k}")
            except OSError:
                pass
            assert ctrl.uncertain_tx
            ctrl.stop_and_verify()
            assert not ser.keyed, f"Peer remained keyed after refresh truncation k={k}"
            assert ctrl.verified_idle and not ctrl.keyed

        # Full-frame 1-bit CRC corruption during refresh
        ser = SimRadioSerial()
        with patch.dict(sys.modules, {"serial": SimpleNamespace(Serial=lambda *a, **kw: ser)}):
            port = fl.StreamPort("mock")
        lk = fl.Link(port)
        lk.want_lz = False
        ctrl = b.TxController(lk, 435_850_000, 0, False)
        ctrl.verify_idle("pre")
        ctrl.key(435_850_000)
        ser.corrupt_byte = 4
        try:
            ctrl.key(435_850_000)
            raise AssertionError("Expected immediate delivery error on corrupted refresh frame")
        except RuntimeError as exc:
            assert "TX ACK timeout: seq=" in str(exc), f"Unexpected error: {exc}"
        assert ctrl.uncertain_tx
        ctrl.stop_and_verify()
        assert not ser.keyed, "Peer remained keyed after corrupted refresh frame"
        assert ctrl.verified_idle and not ctrl.keyed and not ctrl.uncertain_tx


def test_validation_and_h2() -> None:
    for bad_pa, flea in [(-1, False), (256, False), (0, True)]:
        try:
            b.validate_tx_pa(bad_pa, flea)
            raise AssertionError(f"Should reject pa={bad_pa}, flea={flea}")
        except ValueError:
            pass
    for bad_f in (140_000_000, 450_000_000, 435_850_000 + 20_000):
        try:
            b.validate_tx_freq(bad_f, 435_850_000)
            raise AssertionError(f"Should reject {bad_f}")
        except ValueError:
            pass
    hi_tone = [round(5000 * math.sin(2 * math.pi * 2900 * i / 12000)) for i in range(4800)]
    assert b.analyze_pcm(hi_tone, 12000)["h2_db"] is None


def test_lifecycle_alerts_and_restoration() -> None:
    async def nop(*a, **kw):
        pass

    def run_case(case: str) -> tuple[int, str, str, object, object]:
        class MockTX:
            def __init__(self):
                self.f = self.keys = self.stops = self.seq = self.polled_ticket = 0
                self.replies = []
                self.closed = False
                self.lz = None
                self.want_lz = True

            def hello(self, *a):
                if case == "forced_lz":
                    self.lz = ("up", "down", [0, 0])

            def send(self, ty, p):
                assert p[-1] == 1
                p = p[:-1]
                self.seq += 1
                if p == bytes([8, 0]):
                    self.stops += 1
                    if case not in ("ui_refused", "stop_lost", "close_fail"):
                        self.f = 0
                else:
                    _, self.f, _, _, _, _ = struct.unpack("<BIBBBB", p)
                    self.keys += 1
                    if case == "uncertain_first":
                        raise OSError("after accept")
                if case == "lost_refresh" and self.keys == 30 and p != bytes([8, 0]):
                    return self.seq
                if case == "reject_refresh" and self.keys == 30 and p != bytes([8, 0]):
                    self.replies.append((b.PHASED_IQ_ANS, self.seq, 7, b""))
                    return self.seq
                if case != "close_fail":
                    self.replies.append((b.PHASED_IQ_ANS, self.seq, 0, struct.pack("<H", self.seq)))
                return self.seq

            def answers(self):
                a = list(self.replies)
                self.replies.clear()
                return a

            def ask(self, *a, **kw):
                if a == (b.PHASED_IQ, bytes([8, 1])):
                    if case == "unsupported":
                        return 2, b""
                    if case == "busy_flea" and not self.keys:
                        return 0, struct.pack("<HBB", 1, 2, 2)
                    ticket, result, active = self.seq, 2 if self.seq else 0, int(bool(self.f))
                    if case == "delayed" and self.polled_ticket != ticket:
                        self.polled_ticket = ticket
                        result = 1
                    if self.f and case == "wrong_activity":
                        active = 0
                    if self.f and case == "refused":
                        result = 3
                    if self.f and case == "stale_completion":
                        ticket -= 1
                    if self.f and case == "stuck_pending":
                        result = 1
                    if self.stops and case == "stale_stop":
                        ticket -= 1
                    return 0, struct.pack("<HBB", ticket, result, active)
                if self.stops and case == "ui_refused":
                    return 1, b""
                return 0, b"st scr=Home keyed=A" if self.f else b"st scr=Home keyed=-"

            def close(self):
                self.closed = True
                if case == "close_fail":
                    raise OSError("usb vanished on close")

        class MockRX:
            start = close = nop

            def __init__(self):
                self.state = {
                    "sat": {"name": "FO-29", "lin": 1, "dn_nom": "435.85", "open": 1, "rssi": -90, "trim": 4400, "hd": 0},
                    "poll_ok_seq": 1,
                    "audio_enabled": True,
                }
                self.state_seq = 1
                self.tr = 4400
                self.cw = 0
                self.audio = True
                self.idx = 0
                if case == "cached_poll_ok":
                    self.state["sat"]["trim"] = 0
                    self.tr = 0
                if case == "restore_refused":
                    self.state["sat"]["hd"] = 1
                    self.state["audio_enabled"] = False
                    self.cw = 1
                    self.audio = False
                if case == "no_audio_flag":
                    del self.state["audio_enabled"]
                if case == "no_poll_seq":
                    del self.state["poll_ok_seq"]
                if case == "no_trim":
                    del self.state["sat"]["trim"]

            async def cmd(self, d):
                self.state_seq += 1
                if case not in ("cached_poll_ok", "no_poll_seq"):
                    self.state["poll_ok_seq"] += 1
                if case == "restore_refused" and d.get("trim_hz") == 4400:
                    return {"cmd": "sat_set", "ok": False}
                if d["cmd"] == "audio_enable":
                    self.audio = d["enabled"]
                    if case != "no_audio_flag":
                        self.state["audio_enabled"] = self.audio
                if d["cmd"] == "key":
                    self.state["toast"] = "IF Filter: " + ["NAR", "WID", "SSB"][self.idx % 3]
                    self.idx += 1
                    if case == "lost_filter_ack" and self.idx == 1:
                        return None
                self.tr = d.get("trim_hz", self.tr)
                self.cw = d.get("hd", self.cw)
                self.state["sat"].update(trim=self.tr, hd=self.cw)
                if case == "lost_trim_ack" and d.get("trim_hz") == 0:
                    return None
                return {"cmd": d["cmd"], "ok": True}

            async def record(self, dt):
                n = int(dt * 12000)
                if not tx.f:
                    return [i % 100 for i in range(n)]
                hz = abs(tx.f - 435850000 - self.tr + 700 * self.cw)
                if hz < 350 or hz > 2400:
                    return [i % 100 for i in range(n)]
                return [round(3000 * math.sin(2 * math.pi * hz * i / 12000)) for i in range(n)]

        tx = MockTX()
        rx = MockRX()
        args = argparse.Namespace(
            rx_url="https://example.invalid/remote/mock",
            rx_pin="mock",
            tx_port="mock",
            sat="FO-29",
            tx_pa=0,
            flea=False,
            min_snr_db=30.0,
            max_h2_db=-20.0,
            max_track_err_hz=35,
        )
        out, err = io.StringIO(), io.StringIO()
        with patch.object(b.urllib.request, "urlopen", return_value=SimpleNamespace(read=lambda: b'{"token":"mock"}')), \
             patch.object(b, "SimpleWsClient", SimpleNamespace(connect=nop)), \
             patch.object(b, "RemoteRxClient", lambda ws: rx), \
             patch.object(b.fl, "Port", lambda name: tx), \
             patch.object(b.fl, "Link", lambda port: tx), \
             patch.object(b.asyncio, "sleep", nop), \
             patch.object(b, "time", SimpleNamespace(monotonic=lambda c=itertools.count(): next(c) * 0.5, time=lambda c=itertools.count(): next(c) * 0.5, sleep=lambda _: None)), \
             contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = asyncio.run(b.run_bench(args))
        return rc, out.getvalue(), err.getvalue(), tx, rx

    rc, out, err, tx, rx = run_case("nominal")
    assert rc == 0 and tx.want_lz is False and not tx.f and rx.tr == 4400 and rx.audio is True and out.count("[OK]") == 27

    rc, out, err, tx, rx = run_case("delayed")
    assert rc == 0 and tx.polled_ticket == tx.seq and out.count("[OK]") == 27

    for case in ("unsupported", "busy_flea"):
        rc, out, err, tx, rx = run_case(case)
        assert rc == 1 and tx.keys == 0 and tx.stops == 0

    for case in ("refused", "stale_completion", "stuck_pending", "wrong_activity"):
        rc, out, err, tx, rx = run_case(case)
        assert rc == 1 and tx.keys == 1 and tx.stops == 1 and not tx.f

    rc, out, err, tx, rx = run_case("stale_stop")
    assert rc == 2 and "OPERATOR ALERT" in err and not tx.f

    rc, out, err, tx, rx = run_case("forced_lz")
    assert rc == 1 and tx.keys == 0

    rc, out, err, tx, rx = run_case("ui_refused")
    assert rc == 2 and "OPERATOR ALERT" in err and tx.closed and rx.tr == 4400 and rx.audio is True

    rc, out, err, tx, rx = run_case("stop_lost")
    assert rc == 2 and "OPERATOR ALERT" in err and tx.closed and rx.tr == 4400

    rc, out, err, tx, rx = run_case("close_fail")
    assert rc == 2 and "OPERATOR ALERT" in err and tx.closed and rx.tr == 4400 and rx.audio is True

    rc, out, err, tx, rx = run_case("uncertain_first")
    assert rc == 1 and tx.keys == 1 and tx.stops == 1 and not tx.f and rx.tr == 4400

    rc, out, err, tx, rx = run_case("cached_poll_ok")
    assert rc == 1 and tx.keys == 0

    rc, out, err, tx, rx = run_case("lost_trim_ack")
    assert rc == 1 and tx.keys == 0 and rx.tr == 4400

    rc, out, err, tx, rx = run_case("restore_refused")
    assert rc == 1 and rx.cw == 1 and rx.audio is False

    rc, out, err, tx, rx = run_case("no_trim")
    assert rc == 1 and tx.keys == 0

    rc, out, err, tx, rx = run_case("no_audio_flag")
    assert rc == 1 and tx.keys == 0 and rx.audio is True and rx.tr == 4400

    rc, out, err, tx, rx = run_case("no_poll_seq")
    assert rc == 1 and tx.keys == 0 and rx.audio is True and rx.tr == 4400

    rc, out, err, tx, rx = run_case("lost_refresh")
    assert rc == 1 and not tx.f and "OPERATOR ALERT" not in err and tx.keys == 30 and tx.stops == 29 and rx.tr == 4400 and (rx.idx % 3) == 0

    rc, out, err, tx, rx = run_case("reject_refresh")
    assert rc == 1 and not tx.f and "OPERATOR ALERT" not in err and tx.keys == 30 and tx.stops == 29 and rx.tr == 4400 and (rx.idx % 3) == 0

    rc, out, err, tx, rx = run_case("lost_filter_ack")
    assert rc == 1 and not tx.f and "OPERATOR ALERT" not in err and (rx.idx % 3) == 0 and rx.tr == 4400 and rx.audio is True


if __name__ == "__main__":
    test_streamport_write_bounds()
    test_refresh_truncation_and_corruption_recovery()
    test_validation_and_h2()
    test_lifecycle_alerts_and_restoration()
    print("ALL OFFLINE LINEAR_SAT_BENCH REGRESSION TESTS PASSED!")
