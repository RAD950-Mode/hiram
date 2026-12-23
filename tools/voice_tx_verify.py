#!/usr/bin/env python3
"""Accept only complete, verifiable Polar USB-voice bench captures.

Usage:
    python3 tools/voice_tx_verify.py --source capture.ulaw capture.json
    python3 tools/voice_tx_verify.py --source-root recordings results/*.json

Each report needs its sibling ``.diag76`` binary snapshot.  The verifier
checks the frozen on-radio snapshot against the JSON report and the submitted
source bytes.  A quality result requires every source byte to have been
consumed without an in-clip empty read, serial/link fault, rejected byte, or
missed modulation tick.  ``empty_tail`` is deliberately informational: it
records silence after a complete clip and does not invalidate a capture.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import struct
import sys
from pathlib import Path
from typing import Any

DIAG_BYTES = 76
DIAG_VERSION = 1
FNV_OFFSET = 0x811C_9DC5
FNV_PRIME = 0x0100_0193


class EvidenceError(ValueError):
    """The supplied evidence cannot support an RF-quality conclusion."""


def fnv1a(data: bytes) -> int:
    value = FNV_OFFSET
    for byte in data:
        value = ((value ^ byte) * FNV_PRIME) & 0xFFFF_FFFF
    return value


def _u16_pair(word: int) -> tuple[int, int]:
    return word & 0xFFFF, word >> 16


def parse_diag(raw: bytes) -> dict[str, int | bool]:
    """Parse exactly one frozen ``PHASED_IQ [22, 0]`` diagnostic record."""
    if len(raw) != DIAG_BYTES:
        raise EvidenceError(f"diagnostic is {len(raw)} bytes, expected {DIAG_BYTES}")
    words = struct.unpack("<19I", raw)
    version, flags, abort_reason, reserved = struct.unpack("<4B", raw[:4])
    min_wm, max_wm = _u16_pair(words[13])
    max_gap_ms, seq_gaps = _u16_pair(words[14])
    uart_fe, uart_ov = _u16_pair(words[15])
    uart_line, uart_rx_drops = _u16_pair(words[16])
    uart_lost_marks, cable_stalls = _u16_pair(words[17])
    crc_errs, lz_faults = _u16_pair(words[18])
    return {
        "header": words[0],
        "run_id": words[1],
        "expected_n": words[2],
        "offered": words[3],
        "accepted": words[4],
        "rejected": words[5],
        "consumed": words[6],
        "remaining": words[7],
        "discarded": words[8],
        "empty_in_clip": words[9],
        "empty_tail": words[10],
        "missed_ticks": words[11],
        "fnv1a": words[12],
        "version": version,
        "flags": flags,
        "abort_reason": abort_reason,
        "reserved": reserved,
        "min_wm": min_wm,
        "max_wm": max_wm,
        "max_gap_ms": max_gap_ms,
        "seq_gaps": seq_gaps,
        "uart_fe": uart_fe,
        "uart_ov": uart_ov,
        "uart_line": uart_line,
        "uart_rx_drops": uart_rx_drops,
        "uart_lost_marks": uart_lost_marks,
        "cable_stalls": cable_stalls,
        "crc_errs": crc_errs,
        "lz_faults": lz_faults,
        "id_offer_ok": words[3] == words[4] + words[5],
        "id_accept_ok": words[4] == words[6] + words[7] + words[8],
    }


def _report(path: Path) -> dict[str, Any]:
    try:
        value = json.loads(path.read_text())
    except OSError as error:
        raise EvidenceError(f"cannot read report: {error}") from error
    except json.JSONDecodeError as error:
        raise EvidenceError(f"invalid JSON: {error}") from error
    if not isinstance(value, dict) or not isinstance(value.get("diag"), dict):
        raise EvidenceError("report needs an object-valued diag field")
    return value


def _source_from_root(root: Path, source_name: str) -> Path:
    candidate = Path(source_name)
    if candidate.is_absolute() or ".." in candidate.parts:
        raise EvidenceError(f"unsafe source_path {source_name!r}")
    return root / candidate


def verify(report_path: Path, source_path: Path) -> dict[str, int | bool]:
    """Verify one report and return the parsed diagnostic on success."""
    report = _report(report_path)
    diag_path = report_path.with_suffix(".diag76")
    try:
        raw = diag_path.read_bytes()
    except OSError as error:
        raise EvidenceError(
            f"cannot read companion {diag_path.name}: {error}"
        ) from error
    diag = parse_diag(raw)
    listed_hash = report.get("diag_sha256")
    actual_hash = hashlib.sha256(raw).hexdigest()
    if listed_hash != actual_hash:
        raise EvidenceError(
            f"diagnostic SHA-256 mismatch: report={listed_hash!r}, actual={actual_hash}"
        )

    json_diag = report["diag"]
    if set(json_diag) != set(diag):
        missing = sorted(set(diag) - set(json_diag))
        extra = sorted(set(json_diag) - set(diag))
        raise EvidenceError(
            f"diagnostic schema mismatch: missing={missing}, extra={extra}"
        )
    for field, value in diag.items():
        if json_diag[field] != value:
            raise EvidenceError(
                f"diagnostic mismatch for {field}: JSON={json_diag[field]!r}, binary={value!r}"
            )
    events = report.get("events")
    if (
        not diag["run_id"]
        or not isinstance(events, dict)
        or events.get("arm_echo_id") != diag["run_id"]
    ):
        raise EvidenceError(
            "arm acknowledgement missing or different from diagnostic run ID"
        )
    if report.get("run_id") != diag["run_id"]:
        raise EvidenceError(
            f"run ID mismatch: report={report.get('run_id')!r}, binary={diag['run_id']}"
        )

    try:
        source = source_path.read_bytes()
    except OSError as error:
        raise EvidenceError(f"cannot read source {source_path}: {error}") from error
    if not source:
        raise EvidenceError("source clip is empty")
    source_hash = hashlib.sha256(source).hexdigest()
    if report.get("source_bytes") != len(source):
        raise EvidenceError(
            f"source byte count mismatch: report={report.get('source_bytes')!r}, actual={len(source)}"
        )
    if report.get("source_sha256") != source_hash:
        raise EvidenceError(
            f"source SHA-256 mismatch: report={report.get('source_sha256')!r}, actual={source_hash}"
        )
    if report.get("source_fnv1a") != fnv1a(source):
        raise EvidenceError("source FNV-1a mismatch")

    failures: list[str] = []
    if report.get("mode") != "complete":
        failures.append(f"mode={report.get('mode')!r}")
    if report.get("idle_confirmed") is not True:
        failures.append("idle_confirmed is not true")
    if diag["version"] != DIAG_VERSION:
        failures.append(f"unsupported diagnostic version {diag['version']}")
    if diag["flags"] != 1:
        failures.append(
            f"diagnostic flags={diag['flags']:#x}, expected frozen-only 0x1"
        )
    if diag["abort_reason"] != 0:
        failures.append(f"abort_reason={diag['abort_reason']}")
    if diag["reserved"] != 0:
        failures.append(f"reserved={diag['reserved']}")
    for field in ("expected_n", "offered", "accepted", "consumed"):
        if diag[field] != len(source):
            failures.append(f"{field}={diag[field]}, expected {len(source)}")
    for field in (
        "rejected",
        "remaining",
        "discarded",
        "empty_in_clip",
        "missed_ticks",
        "seq_gaps",
        "uart_fe",
        "uart_ov",
        "uart_line",
        "uart_rx_drops",
        "uart_lost_marks",
        "cable_stalls",
        "crc_errs",
        "lz_faults",
    ):
        if diag[field] != 0:
            failures.append(f"{field}={diag[field]}")
    # A zero watermark alone need not lose a tick if the next byte arrives in time.
    # empty_in_clip counts actual missing samples.
    if not 0 <= diag["min_wm"] <= diag["max_wm"] <= 511:
        failures.append("impossible voice ring watermark")
    if not diag["id_offer_ok"] or not diag["id_accept_ok"]:
        failures.append("sample accounting identity failed")
    if diag["fnv1a"] != fnv1a(source):
        failures.append(
            f"diagnostic FNV-1a={diag['fnv1a']:#x}, expected {fnv1a(source):#x}"
        )
    if failures:
        raise EvidenceError("run is not uninterrupted: " + "; ".join(failures))
    return diag


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--source", type=Path, help="exact .ulaw source for one report")
    source.add_argument(
        "--source-root",
        type=Path,
        help="root holding each report's relative source_path",
    )
    parser.add_argument(
        "report",
        type=Path,
        nargs="+",
        help="JSON report emitted by the voice bench runner",
    )
    args = parser.parse_args(argv)
    if args.source and len(args.report) != 1:
        parser.error(
            "--source accepts exactly one report; use --source-root for multiple reports"
        )
    failures = 0
    for report_path in args.report:
        try:
            report = _report(report_path)
            path = (
                args.source
                if args.source
                else _source_from_root(args.source_root, report.get("source_path", ""))
            )
            diag = verify(report_path, path)
        except EvidenceError as error:
            print(f"FAIL {report_path}: {error}", file=sys.stderr)
            failures += 1
        else:
            print(
                f"PASS {report_path}: run_id={diag['run_id']} samples={diag['consumed']} empty_tail={diag['empty_tail']}"
            )
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
