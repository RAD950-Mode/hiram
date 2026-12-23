"""Mode 5 bench CLI must never score an unverified or incomplete test."""

import importlib.util
import struct
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location(
    "aux", Path(__file__).parents[1] / "aux_dig_tx.py"
)
aux = importlib.util.module_from_spec(spec)
spec.loader.exec_module(aux)


class PolarBench(unittest.TestCase):
    def test_encoded_request_and_run_counter_wrap(self):
        link = Mock()
        link.ok.side_effect = [
            bytes([255, 0, 0, 0]),
            b"",
            bytes([0, 0x74, 0, 0]),
            bytes([0, 0xB4, 0, 0]),
            b"st keyed=- mode=off",
        ]
        argv = [
            "aux",
            "--port",
            "mock",
            "--mode",
            "polar-ssb",
            "--freq",
            "28400000",
            "--profile",
            "4",
            "--test-cessb",
            "--lsb",
            "--flea",
            "--param",
            "6000",
        ]
        with (
            patch.object(aux.sys, "argv", argv),
            patch.object(aux.fl, "Port"),
            patch.object(aux.fl, "Link", return_value=link),
            patch.object(aux.time, "sleep"),
        ):
            aux.main()
        calls = link.ok.call_args_list
        self.assertEqual(calls[0].args, (0x67, bytes([23])))
        self.assertEqual(
            calls[1].args,
            (0x67, struct.pack("<BBBIBHB", 9, 5, 128, 28400000, 0, 6000, 0x34)),
        )
        self.assertEqual(calls[4].args, (aux.fl.UI, bytes([2])))
        self.assertEqual(len(calls), 5)

    def test_legacy_firmware_rejected_before_keying(self):
        link = Mock()
        link.ok.side_effect = RuntimeError("bad command")
        argv = ["aux", "--port", "mock", "--mode", "polar-ssb", "--freq", "28400000"]
        with (
            patch.object(aux.sys, "argv", argv),
            patch.object(aux.fl, "Port"),
            patch.object(aux.fl, "Link", return_value=link),
            self.assertRaises(RuntimeError),
        ):
            aux.main()
        link.ok.assert_called_once_with(0x67, bytes([23]))

    def test_rejects_missed_edge_early_abort_wrong_profile_and_intervening_run(self):
        for data in [(8, 0x83, 1), (8, 3, 0), (8, 0x84, 0), (9, 0x83, 0)]:
            link = Mock()
            link.ok.return_value = struct.pack("<BBH", *data)
            with (
                self.subTest(data=data),
                patch.object(aux.time, "sleep"),
                self.assertRaises(RuntimeError),
            ):
                aux.verify_polar(link, 7, 3, 6000)
