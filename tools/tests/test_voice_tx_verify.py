"""Tests for the evidence gate used by USB Polar voice RF measurements."""

import hashlib
import importlib.util
import json
import struct
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).parents[2]
SPEC = importlib.util.spec_from_file_location(
    "voice_tx_verify", ROOT / "tools/voice_tx_verify.py"
)
assert SPEC and SPEC.loader
verify = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verify)


def fnv(data):
    value = verify.FNV_OFFSET
    for byte in data:
        value = ((value ^ byte) * verify.FNV_PRIME) & 0xFFFF_FFFF
    return value


def diagnostic(source, **changes):
    words = [0] * 19
    words[0] = 0x00000101
    words[1] = 17
    for index in (2, 3, 4, 6):
        words[index] = len(source)
    words[12] = fnv(source)
    words[13] = 11 | (440 << 16)
    data = struct.pack("<19I", *words)
    parsed = verify.parse_diag(data)
    parsed.update(changes)
    if changes:
        words[0] = (
            parsed["version"]
            | (parsed["flags"] << 8)
            | (parsed["abort_reason"] << 16)
            | (parsed["reserved"] << 24)
        )
        for index, name in enumerate(
            (
                "run_id",
                "expected_n",
                "offered",
                "accepted",
                "rejected",
                "consumed",
                "remaining",
                "discarded",
                "empty_in_clip",
                "empty_tail",
                "missed_ticks",
                "fnv1a",
            ),
            1,
        ):
            words[index] = parsed[name]
        words[13] = parsed["min_wm"] | (parsed["max_wm"] << 16)
        words[14] = parsed["max_gap_ms"] | (parsed["seq_gaps"] << 16)
        words[15] = parsed["uart_fe"] | (parsed["uart_ov"] << 16)
        words[16] = parsed["uart_line"] | (parsed["uart_rx_drops"] << 16)
        words[17] = parsed["uart_lost_marks"] | (parsed["cable_stalls"] << 16)
        words[18] = parsed["crc_errs"] | (parsed["lz_faults"] << 16)
        data = struct.pack("<19I", *words)
        parsed = verify.parse_diag(data)
    return data, parsed


class VoiceDiagnosticGate(unittest.TestCase):
    def fixture(self, source=b"polar evidence", **changes):
        temp = tempfile.TemporaryDirectory()
        root = Path(temp.name)
        source_path = root / "clip.ulaw"
        source_path.write_bytes(source)
        raw, diag = diagnostic(source, **changes)
        report_path = root / "capture.json"
        diag_path = root / "capture.diag76"
        diag_path.write_bytes(raw)
        report_path.write_text(
            json.dumps(
                {
                    "run_id": diag["run_id"],
                    "events": {"arm_echo_id": diag["run_id"]},
                    "mode": "complete",
                    "idle_confirmed": True,
                    "source_path": "clip.ulaw",
                    "source_bytes": len(source),
                    "source_sha256": hashlib.sha256(source).hexdigest(),
                    "source_fnv1a": fnv(source),
                    "diag_sha256": hashlib.sha256(raw).hexdigest(),
                    "diag": diag,
                }
            )
        )
        return temp, report_path, source_path

    def test_accepts_complete_uninterrupted_evidence(self):
        temp, report, source = self.fixture()
        with temp:
            self.assertEqual(
                verify.verify(report, source)["consumed"], len(source.read_bytes())
            )

    def test_watermark_is_distinct_from_an_empty_read(self):
        temp, report, source = self.fixture(min_wm=0, empty_tail=15)
        with temp:
            self.assertEqual(verify.verify(report, source)["empty_in_clip"], 0)

    def test_rejects_loss_and_inconsistent_counts(self):
        for field in (
            "missed_ticks",
            "uart_rx_drops",
            "seq_gaps",
            "rejected",
            "discarded",
        ):
            temp, report, source = self.fixture(**{field: 1})
            with temp, self.assertRaisesRegex(verify.EvidenceError, field):
                verify.verify(report, source)

    def test_rejects_truncated_or_underrun_stream(self):
        temp, report, source = self.fixture(empty_in_clip=1)
        with temp, self.assertRaisesRegex(verify.EvidenceError, r"empty_in_clip=1"):
            verify.verify(report, source)

    def test_rejects_stale_arm(self):
        temp, report, source = self.fixture()
        with temp:
            data = json.loads(report.read_text())
            data["events"]["arm_echo_id"] += 1
            report.write_text(json.dumps(data))
            with self.assertRaisesRegex(verify.EvidenceError, "acknowledgement"):
                verify.verify(report, source)

    def test_rejects_corrupt_binary_or_report(self):
        temp, report, source = self.fixture()
        with temp:
            report.with_suffix(".diag76").write_bytes(b"bad")
            with self.assertRaisesRegex(verify.EvidenceError, r"expected 76"):
                verify.verify(report, source)

    def test_rejects_unchecked_incomplete_run(self):
        temp, report, source = self.fixture(
            abort_reason=1, flags=19, consumed=3, offered=3, accepted=3
        )
        with temp, self.assertRaisesRegex(verify.EvidenceError, r"not uninterrupted"):
            verify.verify(report, source)


if __name__ == "__main__":
    unittest.main()
