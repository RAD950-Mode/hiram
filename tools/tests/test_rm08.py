"""tools/rm08.py against the simulated RM-08 (stock app, bootloader, our image): framing, the backup, the flasher's
resends and refusals, the packer. No USB.

    python3 -m unittest discover -s tools/tests"""
import contextlib
import io
import os
import re
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import rm08  # noqa: E402

STOCK_ZIP = os.path.expanduser("~/Code/rm08/RM08_V0.14_261118.zip")
STOCK_DECODED = os.path.expanduser("~/Code/rm08/RM08_V0.14_decoded.bin")


def image(size=20000, tag=rm08.MODEL_TAG):
    """A plausible flat image: vectors, the two tags, code-ish bytes."""
    b = bytearray((i * 13 + 5) & 0xFF for i in range(size))
    b[0:4] = (0x20018000).to_bytes(4, "little")
    b[4:8] = (rm08.APP_BASE + 0x191).to_bytes(4, "little")
    for off in rm08.TAG_OFFSETS:
        b[off:off + 12] = tag
    return bytes(b)


def rd(path):
    with open(path, "rb") as f:
        return f.read()


def quiet():
    return contextlib.redirect_stdout(io.StringIO())


class Framing(unittest.TestCase):
    def test_crc_check_value(self):
        self.assertEqual(rm08.crc16(b"123456789"), 0x31C3)

    def test_read_request_matches_the_rust_vector(self):
        # drivers/at32-usbd/src/frame.rs read_request_vector
        r = rm08.encode(rm08.CPS_READ, 0x1240)
        self.assertEqual(r[:7], bytes([0xF0, 0x05, 0x52, 0x12, 0x40, 0x1D, 0x7B]))
        self.assertEqual(r[7:], b"\xff" * 57)
        self.assertEqual(len(r), 64)

    def test_round_trip_and_errors(self):
        r = rm08.encode(rm08.HANDSHAKE, 0, rm08.APP_HELLO)
        f = rm08.decode(r)
        self.assertEqual((f.cmd, f.arg, f.data), (1, 0, rm08.APP_HELLO))
        bad = bytearray(r)
        bad[6] ^= 1
        with self.assertRaises(rm08.FrameError):
            rm08.decode(bad)
        with self.assertRaises(ValueError):
            rm08.encode(rm08.CONSOLE, 0, bytes(58))

    def test_reply_status_is_arg_low_byte(self):
        f = rm08.decode(rm08.encode(rm08.CPS_READ, 0x0006, bytes(32), pad=0))
        self.assertEqual(f.status, rm08.ACK)

    def test_report_descriptor_parse(self):
        # stock's report 0xF0 items (drivers/at32-usbd/src/desc.rs)
        d = bytes.fromhex("06ff000901a101" "85f0090615002600ff7508953f9102" "85f0090715002600ff7508953f8182" "c0")
        self.assertEqual(rm08.report_ids(d)[0xF0], (63 * 8, 63 * 8, 0))


class Probe(unittest.TestCase):
    def test_tells_the_three_apart(self):
        for mode, kind in (("stock", "stock"), ("ferrite", "ferrite"), ("bootloader", "other")):
            dev = rm08.FakeRM08(mode)
            k, _ = rm08.identify(rm08.Radio(dev))
            self.assertEqual(k, kind, mode)
            # Never the bootloader's handshake from probe.
            self.assertFalse(any(rm08.BOOT_HELLO in r for r in dev.sent))

    def test_probe_command_on_stock_leaves_cps_mode(self):
        with quiet():
            self.assertEqual(rm08.main(["--fake", "stock", "probe"]), 0)


class Backup(unittest.TestCase):
    def test_2048_reads_and_the_ram_windows(self):
        dev = rm08.FakeRM08("stock")
        data, info = rm08.backup(rm08.Radio(dev), log=lambda s: None)
        reads = [c for m, c in dev.cmds if c == rm08.CPS_READ]
        self.assertEqual(len(reads), 2048)
        self.assertEqual(len(data), 0x10000)
        flash_part = [a for a in range(0, 0x10000, 32) if a not in rm08.RAM_WINDOWS]
        for a in flash_part[:50] + flash_part[-50:]:
            self.assertEqual(data[a:a + 32], dev.spi[a:a + 32])
        self.assertEqual(sorted(info["not_flash"]), sorted(f"{a:#06x}" for a in rm08.RAM_WINDOWS))
        self.assertEqual(info["version"], "Ver0.14SVer1.00")
        self.assertEqual(dev.state, 0)  # 'E' sent: the radio left CPS mode

    def test_only_read_commands_go_out(self):
        dev = rm08.FakeRM08("stock")
        rm08.backup(rm08.Radio(dev), log=lambda s: None)
        allowed = {rm08.HANDSHAKE, rm08.CPS_VERSION, rm08.CPS_SESSION, rm08.CPS_READ, rm08.CPS_END}
        self.assertEqual({c for _, c in dev.cmds} - allowed, set())

    def test_stops_at_the_first_unexpected_reply(self):
        dev = rm08.FakeRM08("stock")
        real = dev._stock

        def odd(r):
            real(r)
            if rm08.decode(r).cmd == rm08.CPS_READ and rm08.decode(r).arg == 0x0100:
                dev.queue[-1] = rm08.encode(rm08.CPS_READ, 0xE4, b"", pad=0)
        dev._stock = odd
        with self.assertRaises(SystemExit) as e:
            rm08.backup(rm08.Radio(dev), log=lambda s: None)
        self.assertIn("0x0100", str(e.exception))
        self.assertEqual(sum(1 for _, c in dev.cmds if c == rm08.CPS_READ), 0x100 // 32 + 1)

    def test_refuses_a_radio_that_is_not_stock(self):
        with self.assertRaises(SystemExit):
            rm08.backup(rm08.Radio(rm08.FakeRM08("ferrite")), log=lambda s: None)

    def test_backup_command_writes_bin_and_json(self):
        with tempfile.TemporaryDirectory() as d, quiet():
            out = os.path.join(d, "spi.bin")
            self.assertEqual(rm08.main(["--fake", "stock", "backup", out]), 0)
            self.assertEqual(os.path.getsize(out), 0x10000)
            self.assertTrue(os.path.exists(os.path.join(d, "spi.json")))

    def test_no_write_commands_in_the_tool(self):
        # Safety rule 6: the tool has no stock write, erase, set-address/data/CRC package or picture command (the
        # simulated radio's part is left out: it names what it must never see).
        with open(rm08.__file__) as f:
            src = f.read()
        code = src.split('"""', 2)[2].split("# ---- the simulated radio")[0]
        code += src.split("# ---- the conversation")[1]
        for pat in (r"\b0x(57|13|12|10|05)\b", r"ord\(\"[WTX]\"\)", "AT\\+"):
            self.assertIsNone(re.search(pat, code), pat)


class Flash(unittest.TestCase):
    def run_flash(self, data, faults=None):
        dev = rm08.FakeRM08("bootloader", faults=faults)
        n = rm08.flash(rm08.Radio(dev, timeout_ms=1), data, log=lambda s: None)
        return dev, n

    def test_round_trip(self):
        img = image(5000)
        dev, n = self.run_flash(img)
        self.assertEqual(n, 90)  # ceil(5000 / 56)
        self.assertEqual(dev.count, 90)
        self.assertEqual(dev.image, img + bytes(90 * 56 - 5000))
        self.assertTrue(dev.finished)
        self.assertEqual(dev.cmds[0], ("bootloader", rm08.HANDSHAKE))
        self.assertEqual(rm08.decode(dev.sent[0]).data, rm08.BOOT_HELLO)

    def test_silence_is_resent(self):
        dev, _ = self.run_flash(image(5000), {"drop": {7: 3, "count": 1}})
        self.assertEqual(sum(1 for r in dev.sent if rm08.decode(r).cmd == rm08.BL_DATA
                             and rm08.decode(r).arg == 7), 4)
        self.assertTrue(dev.finished)

    def test_too_much_silence_stops(self):
        with self.assertRaises(SystemExit) as e:
            self.run_flash(image(5000), {"drop": {7: 4}})
        self.assertIn("packet 7", str(e.exception))

    def test_data_error_is_resent_other_errors_stop(self):
        dev, _ = self.run_flash(image(5000), {"error": {3: 0xE2}})
        self.assertTrue(dev.finished)
        for code in (0xE1, 0xE3, 0xE4):
            with self.assertRaises(SystemExit):
                self.run_flash(image(5000), {"error": {3: code}})

    def test_refusals(self):
        for bad in (image(tag=b"RT-950      "), image(300), image()[:4] + b"\0\0\0\0" + image()[8:]):
            self.assertTrue(rm08.image_problems(bad))
        with tempfile.TemporaryDirectory() as d, quiet():
            p = os.path.join(d, "x.binX")
            with open(p, "wb") as f:
                f.write(image(tag=b"RT-950      "))
            self.assertEqual(rm08.main(["--fake", "bootloader", "flash", p, "--yes"]), 2)

    def test_needs_yes(self):
        with tempfile.TemporaryDirectory() as d, quiet() as out:
            p = os.path.join(d, "x.binX")
            with open(p, "wb") as f:
                f.write(image(5000))
            self.assertEqual(rm08.main(["--fake", "bootloader", "flash", p]), 1)
        self.assertIn("nothing sent", out.getvalue())

    def test_synthetic_stock_size_is_7769_packets(self):
        self.assertEqual(len(rm08.packets(bytes(435064))), 7769)

    @unittest.skipUnless(os.path.exists(STOCK_ZIP), "stock V0.14 zip not here")
    def test_stock_v014_is_7769_packets(self):
        data = rm08.stock_binx_from_zip(STOCK_ZIP)
        self.assertEqual(len(data), 435064)
        self.assertEqual(rm08.image_problems(data), [])
        dev, n = self.run_flash(data)
        self.assertEqual(n, 7769)
        self.assertEqual(sum(1 for c in dev.cmds if c[1] == rm08.BL_DATA), 7769)
        self.assertEqual(dev.image, data)

    @unittest.skipUnless(os.path.exists(STOCK_ZIP) and os.path.exists(STOCK_DECODED), "stock files not here")
    def test_crypt_decodes_stock(self):
        data = rm08.stock_binx_from_zip(STOCK_ZIP)
        with open(STOCK_DECODED, "rb") as f:
            self.assertEqual(rm08.crypt(data), f.read())


class EnterBootloader(unittest.TestCase):
    def test_u_after_the_version(self):
        dev = rm08.FakeRM08("stock")
        r = rm08.Radio(dev)
        rm08.cps_open(r)
        rm08.expect_ack(r.request(rm08.CPS_TO_BOOT), rm08.CPS_TO_BOOT, "U")
        self.assertEqual(dev.mode, "bootloader")

    def test_needs_yes(self):
        with quiet():
            self.assertEqual(rm08.main(["--fake", "stock", "enter-bootloader"]), 1)
            self.assertEqual(rm08.main(["--fake", "stock", "enter-bootloader", "--yes"]), 0)


class Pack(unittest.TestCase):
    def test_pack_pads_and_round_trips(self):
        img = image(10000)
        with tempfile.TemporaryDirectory() as d, quiet():
            src, dst = os.path.join(d, "a.bin"), os.path.join(d, "a.binX")
            with open(src, "wb") as f:
                f.write(img)
            self.assertEqual(rm08.main(["pack", src, dst]), 0)
            with open(dst, "rb") as f:
                out = f.read()
        self.assertEqual(len(out) % 56, 0)
        self.assertGreaterEqual(len(out) - len(img), 1024)
        self.assertEqual(out[:0x800], img[:0x800])
        self.assertNotEqual(out[0x800:len(img)], img[0x800:])
        self.assertEqual(rm08.crypt(out)[:len(img)], img)
        self.assertEqual(rm08.image_problems(out), [])

    def test_pack_refuses_a_foreign_image(self):
        with tempfile.TemporaryDirectory() as d, quiet():
            src = os.path.join(d, "a.bin")
            with open(src, "wb") as f:
                f.write(image(tag=b"RT-950      "))
            self.assertEqual(rm08.main(["pack", src, os.path.join(d, "o")]), 2)


class Console(unittest.TestCase):
    def test_lines_over_usb(self):
        out = io.StringIO()
        rm08.console(rm08.Radio(rm08.FakeRM08("ferrite")), ["sys", "nope"], out=out, idle_ms=50)
        self.assertIn("uid 001122334455667788990011", out.getvalue())
        self.assertIn("unknown command", out.getvalue())

    def test_refuses_stock(self):
        with self.assertRaises(SystemExit):
            rm08.console(rm08.Radio(rm08.FakeRM08("stock")), ["sys"], out=io.StringIO())

    def test_terminal_keystrokes_over_usb(self):
        dev = rm08.FakeRM08("ferrite")
        out = io.StringIO()
        rm08.terminal(rm08.Radio(dev), ["sys\\r"], out=out, idle_ms=50)
        self.assertIn("uid 001122334455667788990011", out.getvalue())
        # the handshake first, then the keys in CONSOLE reports with the escape made a byte
        self.assertEqual(dev.cmds[0], ("ferrite", rm08.HANDSHAKE))
        sent = b"".join(rm08.decode(r).data for r in dev.sent if rm08.decode(r).cmd == rm08.CONSOLE)
        self.assertEqual(sent, b"sys\r")

    def test_console_command_defaults_to_keystrokes(self):
        with quiet() as o:
            self.assertEqual(rm08.main(["--fake", "ferrite", "console", "sys\\r"]), 0)
            self.assertEqual(rm08.main(["--fake", "ferrite", "console", "--lines", "sys"]), 0)

    def test_usb_port_carries_long_writes_in_order(self):
        dev = rm08.FakeRM08("ferrite")
        r = rm08.Radio(dev)
        rm08.identify(r)
        port = rm08.UsbPort(r)
        port.write(bytes(range(200)) + b"\r")
        reports = [rm08.decode(x) for x in dev.sent[1:]]
        self.assertEqual([f.arg for f in reports], [0, 1, 2, 3])
        self.assertTrue(all(len(f.data) <= rm08.MAX_DATA for f in reports))


class LinkHello(unittest.TestCase):
    """Ferrite's link over the USB console pipe: HELLO's model byte (2 = RM-08); none means the RT-950 Pro."""

    def test_rm08_model_byte(self):
        out = io.StringIO()
        self.assertEqual(rm08.link_hello(rm08.Radio(rm08.FakeRM08("ferrite")), out=out), 2)
        self.assertIn("radio: RM-08 (model byte 2)", out.getvalue())
        self.assertIn("lists generation 0x12345678", out.getvalue())

    def test_no_byte_is_the_rt950(self):
        dev = rm08.FakeRM08("ferrite")
        dev.model = None
        out = io.StringIO()
        self.assertEqual(rm08.link_hello(rm08.Radio(dev), out=out), 1)
        self.assertIn("RT-950 Pro (model byte 1, none sent)", out.getvalue())

    def test_command_and_refuses_stock(self):
        with quiet():
            self.assertEqual(rm08.main(["--fake", "ferrite", "link-hello"]), 0)
        with self.assertRaises(SystemExit):
            rm08.link_hello(rm08.Radio(rm08.FakeRM08("stock")), out=io.StringIO())


class FerriteBootloader(unittest.TestCase):
    def test_u_straight_after_the_handshake(self):
        dev = rm08.FakeRM08("ferrite")
        with quiet():
            self.assertEqual(rm08.main(["--fake", "ferrite", "enter-bootloader", "--yes"]), 0)
        r = rm08.Radio(dev)
        rm08.identify(r)
        rm08.expect_ack(r.request(rm08.CPS_TO_BOOT), rm08.CPS_TO_BOOT, "U")
        self.assertEqual(dev.mode, "bootloader")
        self.assertNotIn(("ferrite", rm08.CPS_VERSION), dev.cmds)

    def test_u_before_the_handshake_is_refused(self):
        dev = rm08.FakeRM08("ferrite")
        f = rm08.Radio(dev).request(rm08.CPS_TO_BOOT)
        self.assertEqual(f.status, 0xE3)
        self.assertEqual(dev.mode, "ferrite")


class ReaderDumps(unittest.TestCase):
    """dump-mcu and dump-spi against the reader image's RM-08 build as simulated (FakeReader)."""

    READ_ONLY = ("help", "sys", "flash", "flashcrc", "mdump", "fdump", "fdumpz")

    def spi(self):
        # 1 MB: a text-like stretch (deflated), random bytes (sent raw), erased sectors, a partial chunk's worth.
        import random
        rnd = random.Random(5)
        b = bytearray(b"\xff" * 0x100000)
        b[0:0x9000] = bytes((i * 7 >> 3) & 0xFF for i in range(0x9000))
        b[0x20000:0x24000] = bytes(rnd.randrange(256) for _ in range(0x4000))
        b[0x90000:0x90100] = (b"boot picture" * 22)[:0x100]
        assert len(b) == 0x100000
        return bytes(b)

    def link(self, dev, idle=0.2, log=None):
        with quiet():
            return rm08.open_reader(rm08.Radio(dev), log=log or (lambda s: None), idle=idle)

    def only_reads(self, dev):
        for line in dev.lines:
            self.assertIn(line.split()[0] if line.split() else "", self.READ_ONLY + ("",), line)

    def test_mcu_in_chunks_read_twice(self):
        dev = rm08.FakeReader()
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "mcu.bin")
            data, info = rm08.dump_mcu(self.link(dev), out, chunk=0x4000, log=lambda s: None)
            self.assertEqual(rd(out), dev.mcu)
            self.assertFalse(os.path.exists(out + ".part"))
            self.assertEqual(info["bytes"], 0x10000)
            self.assertTrue(os.path.exists(os.path.join(d, "mcu.json")))
        mdumps = [ln for ln in dev.lines if ln.startswith("mdump")]
        self.assertEqual(len(mdumps), 8, "4 chunks, each twice")
        self.assertEqual(mdumps[0], "mdump 0x8000000 16384")
        self.only_reads(dev)

    def test_a_bad_line_with_a_good_sum_is_caught_by_the_second_read(self):
        dev = rm08.FakeReader(faults={"mdump_bad": {0x08004020: 1}})
        log = []
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "mcu.bin")
            rm08.dump_mcu(self.link(dev), out, chunk=0x4000, log=log.append)
            self.assertEqual(rd(out), dev.mcu)
        self.assertTrue(any("reads differ" in m for m in log), log)

    def test_mcu_resumes_from_the_part_file(self):
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "mcu.bin")
            # Silent part way: 2 reports a command line ("mdump ...\r" is 1 report) -> the 3rd chunk's reads never come.
            dev = rm08.FakeReader(faults={"silent_after": 6})
            with self.assertRaises(SystemExit) as e:
                rm08.dump_mcu(self.link(dev), out, chunk=0x4000, log=lambda s: None)
            self.assertIn("goes on from there", str(e.exception))
            have = os.path.getsize(out + ".part")
            self.assertEqual(have % 0x4000, 0)
            self.assertGreater(have, 0)
            dev2 = rm08.FakeReader()
            rm08.dump_mcu(self.link(dev2), out, chunk=0x4000, log=lambda s: None)
            self.assertEqual(rd(out), dev2.mcu)
            first = [ln for ln in dev2.lines if ln.startswith("mdump")][0]
            self.assertEqual(first, f"mdump {0x08000000 + have:#x} 16384")

    def test_both_dumps_into_one_fbin(self):
        """BACKUP-16: dump-spi and dump-mcu into one .fbin, Ferrite Console's backup (spi.bin, mcu.bin, radio rm08,
        the radio's ID as About shows it); each dump keeps the other's part; stock-image, install and restore read it."""
        import zipfile
        dev = rm08.FakeReader(spi=self.spi())
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "rm08.fbin")
            rm08.dump_spi(self.link(dev), out, piece=0x40000, log=lambda s: None)
            m, spi, mcu = rm08.read_fbin(out)
            self.assertEqual((spi, mcu), (dev.spi, None))
            self.assertFalse(os.path.exists(out + ".spi.part") or os.path.exists(os.path.join(d, "rm08.json")))
            rm08.dump_mcu(self.link(rm08.FakeReader(spi=self.spi())), out, chunk=0x4000, log=lambda s: None)
            m, spi, mcu = rm08.read_fbin(out)
            self.assertEqual((spi, mcu), (dev.spi, dev.mcu), "the SPI dump kept")
            self.assertEqual((m["format"], m["version"], m["radio"]), ("ferrite-backup", 1, "rm08"))
            self.assertEqual(m["radio_id"], rm08.uid_from_sys(b"uid 0011223344556677889900AA"))
            self.assertRegex(m["radio_id"], r"^[0-9A-Z]{5}( [0-9A-Z]{5}){3}$")
            self.assertEqual(m["spi"]["file"], "spi.bin")
            self.assertEqual(m["mcu"]["sha256"], __import__("hashlib").sha256(dev.mcu).hexdigest())
            self.assertIn("Winbond", m["chip"])
            self.assertEqual(rm08.read_spi_backup(out), (dev.spi, m["radio_id"]))
            self.assertEqual(rm08.read_mcu_backup(out), dev.mcu)
            with zipfile.ZipFile(out) as z:
                self.assertEqual(z.namelist(), ["manifest.json", "spi.bin", "mcu.bin"])
            # A changed byte: refused
            bad = os.path.join(d, "bad.fbin")
            with zipfile.ZipFile(out) as z, zipfile.ZipFile(bad, "w") as w:
                for n in z.namelist():
                    b = z.read(n)
                    w.writestr(n, b[:-1] + bytes([b[-1] ^ 1]) if n == "spi.bin" else b)
            with self.assertRaises(SystemExit):
                rm08.read_fbin(bad)
            # The older two-file backup still reads
            raw = os.path.join(d, "spi.bin")
            with open(raw, "wb") as f:
                f.write(dev.spi)
            self.assertEqual(rm08.read_spi_backup(raw), (dev.spi, None))

    def test_mcu_refused_range(self):
        with self.assertRaises(rm08.DumpError):
            rm08.mdump(self.link(rm08.FakeReader()), 0x08100000, 32)

    def test_spi_whole_chip_coded_and_checked(self):
        dev = rm08.FakeReader(spi=self.spi())
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "spi.bin")
            data, info = rm08.dump_spi(self.link(dev), out, piece=0x40000, log=lambda s: None)
            self.assertEqual(rd(out), dev.spi)
            self.assertEqual(info["flashcrc"], info["crc32"])
        self.assertEqual([ln for ln in dev.lines if ln.startswith("fdump")][:2],
                         ["fdumpz 0x0 0x40000", "fdumpz 0x40000 0x40000"])
        self.assertIn("flashcrc", dev.lines)
        self.only_reads(dev)

    def test_spi_raw_and_twice(self):
        dev = rm08.FakeReader(spi=self.spi()[:0x40000])
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "spi.bin")
            rm08.dump_spi(self.link(dev), out, piece=0x20000, passes=2, z=False, log=lambda s: None)
            self.assertEqual(rd(out), dev.spi)
        self.assertEqual(sum(ln.startswith("fdump ") for ln in dev.lines), 4)

    def test_a_broken_frame_is_sent_again(self):
        dev = rm08.FakeReader(spi=self.spi(), faults={"frame_bad": {0x20000: 1, "end": 1}})
        log = []
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "spi.bin")
            rm08.dump_spi(self.link(dev, idle=0.05, log=log.append), out, log=log.append)
            self.assertEqual(rd(out), dev.spi)
        self.assertEqual(sum("CRC wrong" in m for m in log), 2, log)

    def test_flashcrc_mismatch_keeps_the_part_file(self):
        dev = rm08.FakeReader(faults={"flashcrc_bad": True})
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "spi.bin")
            with self.assertRaises(SystemExit) as e:
                rm08.dump_spi(self.link(dev), out, log=lambda s: None)
            self.assertIn("--fresh --passes 2", str(e.exception))
            self.assertFalse(os.path.exists(out))
            self.assertEqual(os.path.getsize(out + ".part"), len(dev.spi))

    def test_commands_and_not_the_reader(self):
        with tempfile.TemporaryDirectory() as d:
            with quiet():
                self.assertEqual(rm08.main(["--fake", "reader", "dump-mcu", os.path.join(d, "m.bin")]), 0)
                self.assertEqual(rm08.main(["--fake", "reader", "dump-spi", os.path.join(d, "s.bin")]), 0)
            self.assertEqual(os.path.getsize(os.path.join(d, "m.bin")), 0x10000)
        with self.assertRaises(SystemExit):
            with quiet():
                rm08.open_reader(rm08.Radio(rm08.FakeRM08("ferrite")), idle=0.05)
        with self.assertRaises(SystemExit):
            rm08.open_reader(rm08.Radio(rm08.FakeRM08("stock")))

    def test_u_to_the_bootloader_from_the_reader(self):
        dev = rm08.FakeReader()
        with quiet():
            self.assertEqual(rm08.main(["--fake", "reader", "enter-bootloader", "--yes"]), 0)
        r = rm08.Radio(dev)
        rm08.identify(r)
        rm08.expect_ack(r.request(rm08.CPS_TO_BOOT), rm08.CPS_TO_BOOT, "U")
        self.assertEqual(dev.mode, "bootloader")


if __name__ == "__main__":
    unittest.main()


class StockImageAndLimits(unittest.TestCase):
    """Bench, Dec 7, 2026: the RM-08 has 960 KB of flash; stock's icons live past its .binX; the bootloader's
    staged-update magic must never come from an image; nothing ever goes below 0x08004000."""

    def flat(self, n):
        img = bytearray(b"\xff" * n)
        img[0:8] = (0x20018000).to_bytes(4, "little") + (rm08.APP_BASE + 0x801).to_bytes(4, "little")
        for off in rm08.TAG_OFFSETS:
            img[off:off + 12] = rm08.MODEL_TAG
        return img

    def test_app_ends_at_960_kb(self):
        self.assertEqual(rm08.APP_BASE + rm08.APP_MAX, 0x080F0000)
        self.assertTrue(any("more than the app area" in b for b in rm08.image_problems(bytes(self.flat(rm08.APP_MAX + 1)))))
        self.assertEqual(rm08.image_problems(bytes(self.flat(rm08.APP_MAX))), [])

    def test_staged_magic_refused_flat_and_packed(self):
        img = self.flat(0x7C000 + 0x1000)
        img[0x7C000:0x7C002] = rm08.STAGED_MAGIC
        self.assertTrue(any("0xA55A" in b for b in rm08.image_problems(bytes(img))))
        self.assertTrue(any("0xA55A" in b for b in rm08.image_problems(rm08.crypt(bytes(img)))))

    def test_stock_image_joins_app_and_icons_never_below_app_base(self):
        app = self.flat(0x6A378)
        app[0x1000:0x6A378] = bytes((i * 7) & 0x7F for i in range(0x6A378 - 0x1000))
        mcu = bytearray(b"\xff" * 0xF0000)
        mcu[0:0x4000] = b"\xbb" * 0x4000                 # the bootloader: must not appear in the result
        mcu[0x4000:0x4000 + len(app)] = app
        mcu[0x80000:0xA7FC0] = b"\x57\x04" * ((0xA7FC0 - 0x80000) // 2)
        img, notes = rm08.stock_image(rm08.crypt(bytes(app)), bytes(mcu))
        self.assertEqual(img[:len(app)], bytes(app))
        self.assertEqual(rm08.APP_BASE + len(img), 0x080A7FC0)
        self.assertEqual(img[0x7C000:0x7C004], b"\x57\x04\x57\x04")
        self.assertNotIn(b"\xbb" * 64, img)
        other = bytearray(mcu)
        other[0x60000] ^= 0xFF
        with self.assertRaises(SystemExit):
            rm08.stock_image(rm08.crypt(bytes(app)), bytes(other))
