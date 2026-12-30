#!/usr/bin/env python3
"""Host tests for the update file (decision 335; UPD-20, UPD-21, UPD-24): `python3 -m unittest tools/test_ffw.py`.

Builds `.ffw` files with a throwaway key and has the installers' logic (tools/ffw.py, which flash.py uses) take a
good one and refuse an unsigned one without the developer flag, another key's, a changed byte, and parts aimed at
calibration, the update area, the layout header or outside the parts' regions, whatever the manifest says. The
part writer runs against a fake radio.
"""
import io
import json
import os
import struct
import sys
import tempfile
import unittest
import zipfile
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ffw  # noqa: E402

SEED = bytes(range(32))
BUILD = "abc1234"


def part(magic, body, build=BUILD):
    return struct.pack("<4sHH16sII", magic, 1, 0, build.encode(), len(body), zlib.crc32(body)) + body


def make(parts=None, sign=True, build=BUILD, edit=None, extra=None):
    """A .ffw's bytes and the test key's public key text. `edit(manifest)` changes the manifest before signing;
    `extra` adds files after."""
    btf = bytes(range(256)) * 40
    if parts is None:
        parts = [("text-en.bin", part(b"FTXT", b"\x01\x00\x00\x00\x08\x00\x00\x02hi"), 0x090000, 0x10000),
                 ("logo.bin", part(b"FLGO", b"\x00" * 100), 0x240000, 0x8000)]
    m = ffw.make_manifest(btf, parts, "tx", build, "0.9.0")
    if edit:
        edit(m)
    data = json.dumps(m).encode()
    sig, pub = ffw.minisign_sig(SEED, data)
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as z:
        z.writestr("manifest.json", data)
        if sign:
            z.writestr("manifest.minisig", sig)
        z.writestr("firmware.btf", btf)
        for n, b, _, _ in parts:
            z.writestr(f"spi/{n}", b)
        for n, b in (extra or {}).items():
            z.writestr(n, b)
    return out.getvalue(), pub


def problems(b, pub, dev=False):
    try:
        ffw.check(b, dev_unsigned=dev, pubkey_text=pub)
        return []
    except ffw.Refused as e:
        return e.problems


class Check(unittest.TestCase):
    def test_a_signed_file_installs(self):
        b, pub = make()
        m, entries, signed = ffw.check(b, pubkey_text=pub)
        self.assertTrue(signed)
        self.assertEqual([(n, a) for n, a, _ in ffw.spi_parts(m, entries)], [("spi/text-en.bin", 0x090000), ("spi/logo.bin", 0x240000)])

    def test_an_older_file_with_the_terminal_pages_installs(self):
        """The VT100 pages' part (term-vt.bin at 0x248000) went with the pages; a .ffw from before still has it, and
        installs whole: the slot is in the boot screens region parts may use, left unused by today's firmware."""
        parts = [("text-en.bin", part(b"FTXT", b"\x01\x00\x00\x00\x08\x00\x00\x02hi"), 0x090000, 0x10000),
                 ("term-vt.bin", part(b"FVTP", b"\x00" * 300), 0x248000, 0x8000)]
        b, pub = make(parts)
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        self.assertEqual([(n, a) for n, a, _ in ffw.spi_parts(m, entries)], [("spi/text-en.bin", 0x090000), ("spi/term-vt.bin", 0x248000)])

    def test_the_pack_tool_makes_a_file_check_takes(self):
        with tempfile.TemporaryDirectory() as d:
            open(os.path.join(d, "x.btf"), "wb").write(b"\0" * 2048)
            open(os.path.join(d, "text-en.bin"), "wb").write(part(b"FTXT", b"body"))
            json.dump([{"file": "text-en.bin", "magic": "FTXT", "addr": 0x090000, "max": 0x10000}], open(os.path.join(d, "parts.json"), "w"))
            ffw.pack(os.path.join(d, "x.ffw"), os.path.join(d, "x.btf"), d, "tx", BUILD, "0.9.0")
            with zipfile.ZipFile(os.path.join(d, "x.ffw")) as z:
                first = z.infolist()[0]
                self.assertEqual((first.filename, first.compress_type), ("manifest.json", zipfile.ZIP_STORED))
            self.assertIn("unsigned", " ".join(problems(open(os.path.join(d, "x.ffw"), "rb").read(), None)))
            m, _, signed = ffw.check(open(os.path.join(d, "x.ffw"), "rb"), dev_unsigned=True)
            self.assertFalse(signed)
            # the signature goes in second, as CI puts it
            sig, pub = ffw.minisign_sig(SEED, ffw.read(open(os.path.join(d, "x.ffw"), "rb"))[0])
            ffw.add_sig(os.path.join(d, "x.ffw"), sig)
            self.assertTrue(ffw.check(open(os.path.join(d, "x.ffw"), "rb"), pubkey_text=pub)[2])

    def test_unsigned_needs_the_dev_flag(self):
        b, pub = make(sign=False)
        self.assertIn("unsigned", problems(b, pub)[0])
        self.assertEqual(problems(b, pub, dev=True), [])

    def test_another_key_is_refused(self):
        b, _ = make()
        _, other = ffw.minisign_sig(bytes(32), b"x")
        self.assertTrue(any("signature" in p for p in problems(b, other)))
        # the release key: a test key's signature is never taken for it
        self.assertTrue(problems(b, open(ffw.PUBKEY).read()))

    def test_a_changed_byte_is_refused(self):
        b, pub = make()
        z = zipfile.ZipFile(io.BytesIO(b))
        out = io.BytesIO()
        with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as w:
            for i in z.infolist():
                d = z.read(i)
                if i.filename == "firmware.btf":
                    d = d[:100] + bytes([d[100] ^ 1]) + d[101:]
                w.writestr(i.filename, d)
        self.assertTrue(any("SHA-256" in p for p in problems(out.getvalue(), pub)))
        # a damaged zip
        self.assertTrue(problems(b.replace(b"\x10\x11\x12", b"\x10\x11\x13", 1), pub))
        # the manifest changed after signing: the signature fails
        out = io.BytesIO()
        with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as w:
            for i in z.infolist():
                d = z.read(i)
                if i.filename == "manifest.json":
                    d = d.replace(b'"version": "0.9.0"', b'"version": "0.9.1"')
                w.writestr(i.filename, d)
        self.assertTrue(any("signature" in p for p in problems(out.getvalue(), pub)))

    def test_parts_aimed_at_protected_ranges_are_refused_even_signed(self):
        for addr, most, what in [(0x00F000, 0x1000, "calibration"), (0x00E000, 0x1000, "migration mark"),
                                 (0x00E000, 0x2000, "calibration"), (0x000000, 0x1000, "layout header"),
                                 (0x300000, 0x1000, "update area"), (0x2FF000, 0x2000, "update area"),
                                 (0x010000, 0x1000, "outside"), (0x2C0000, 0x1000, "outside"),
                                 (0x091800, 0x1000, "sector")]:
            def edit(m, addr=addr, most=most):
                m["files"][1]["addr"] = addr
                m["files"][1]["max"] = most
            b, pub = make(edit=edit)
            p = problems(b, pub)
            self.assertTrue(any(what in x for x in p), f"0x{addr:06X}: {p}")

    def test_a_part_past_its_maximum_is_refused(self):
        def edit(m):
            m["files"][1]["max"] = 8
        b, pub = make(edit=edit)
        self.assertTrue(any("more than" in p for p in problems(b, pub)))

    def test_a_part_of_another_build_is_refused(self):
        parts = [("text-en.bin", part(b"FTXT", b"x", build="zzz9999"), 0x090000, 0x10000)]
        b, pub = make(parts=parts)
        self.assertTrue(any("doesn't name this build" in p for p in problems(b, pub)))

    def test_the_airline_table_needs_its_own_header_not_a_builds(self):
        """ACARS-6, decision 495: airlines.bin at 0x0C0000 is checked by its FAIR header, size and CRC."""
        rows = b"AAAAL" + b"American Airlines".ljust(24, b"\0") + b"ACACA" + b"Air Canada".ljust(24, b"\0")
        table = struct.pack("<4sHHI4x", b"FAIR", 1, 2, zlib.crc32(rows)) + rows
        good = [("airlines.bin", table, 0x0C0000, 0x8000)]
        b, pub = make(parts=good, build="zzz9999")
        self.assertEqual(problems(b, pub), [])
        self.assertEqual(ffw.airline_rows(table), 2)
        for bad, why in [(table[:-1], "cut"), (table + b"\0", "padded"), (table[:16] + rows[:-1] + b"x", "a changed row"),
                         (part(b"FAIR", table), "a build header"), (b"FAIR" + table[4:6] + b"\0\0" + table[8:16], "no rows")]:
            b, pub = make(parts=[("airlines.bin", bad, 0x0C0000, 0x8000)])
            self.assertTrue(any("not an airline table" in p for p in problems(b, pub)), why)
        b, pub = make(parts=[("airlines.bin", table, 0x0C8000, 0x1000)])
        self.assertTrue(any("outside" in p for p in problems(b, pub)), "past the airline table's region")

    def test_unlisted_files_and_other_formats_are_refused(self):
        b, pub = make(extra={"spi/evil.bin": b"x"})
        self.assertTrue(any("doesn't list" in p for p in problems(b, pub)))

        def edit(m):
            m["format"] = "ferrite-update-9"
        b, pub = make(edit=edit)
        self.assertTrue(problems(b, pub))
        self.assertTrue(problems(b"not a zip", None))


class FakeRadio:
    """Ferrite's side of DATA_READ/DATA_WRITE (LINK-59, LINK-60) over a 4 MB chip, `busy` now and then."""

    def __init__(self, layouts=(3, 3)):
        self.chip = bytearray(b"\xff" * (4 << 20))
        self.ops, self.n, self.stamped = [], 0, False
        # protocol 1's HELLO answer: protocol, max payload, may go on, version, build, caps, layouts, lists generation
        self.hello = bytes([1, 240, 1, 7]) + b"Ferrite" + bytes([1, 0]) + bytes(layouts) + bytes(4)

    def ask(self, ty, p):
        self.n += 1
        if self.n % 7 == 0:
            return ffw.BUSY, b""
        if ty == ffw.DATA_WRITE and p[0] == 0:
            a = struct.unpack("<I", p[1:5])[0]
            # the radio's own guard (LINK-60): never calibration, the boot fonts, the update area, the header or mark
            assert 0x010000 <= a < 0x300000 and not ffw.BOOT_FONTS[0] <= a < ffw.BOOT_FONTS[1]
            self.chip[a:a + 4096] = b"\xff" * 4096
            self.ops.append(("erase", a))
        elif ty == ffw.DATA_WRITE and p[0] == 1:
            a, d = struct.unpack("<I", p[1:5])[0], p[5:]
            assert len(d) <= 64 and a // 256 == (a + len(d) - 1) // 256
            self.chip[a:a + len(d)] = bytes(x & y for x, y in zip(self.chip[a:a + len(d)], d))
            self.ops.append(("program", a))
        elif ty == ffw.DATA_WRITE and p[0] == 2:
            self.stamped = True
        elif ty == ffw.DATA_READ and p[0] == 0:
            a, n = struct.unpack("<I", p[1:5])[0], p[5]
            return ffw.OK, bytes(self.chip[a:a + n])
        elif ty == ffw.DATA_READ and p[0] == 1:
            a, n = struct.unpack("<II", p[1:9])
            return ffw.OK, struct.pack("<I", zlib.crc32(bytes(self.chip[a:a + n])))
        return ffw.OK, b""


class Clock:
    t = 0.0

    def time(self):
        return self.t

    def sleep(self, s):
        self.t += s


class Write(unittest.TestCase):
    def test_parts_are_written_read_back_and_stamped(self):
        b, pub = make()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        r = FakeRadio()
        ffw.write_parts(r.ask, r.hello, ffw.spi_parts(m, entries), say=lambda s: None, clock=Clock())
        for n, a, d in ffw.spi_parts(m, entries):
            self.assertEqual(bytes(r.chip[a:a + len(d)]), d, n)
        self.assertTrue(r.stamped)
        self.assertEqual({a for op, a in r.ops if op == "erase"}, {0x090000, 0x240000})

    def test_a_damaged_frame_is_sent_again(self):
        """A frame the radio answers "bad frame" did nothing: it is sent again, and the parts and their stamp go in
        (black in Low Power Mode, Dec 27, 2026: the install gave up half way and the radio showed no channels)."""
        b, pub = make()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        r, n = FakeRadio(), [0]

        def ask(ty, payload):
            n[0] += 1
            return (ffw.BAD_FRAME, b"") if n[0] % 5 == 0 else r.ask(ty, payload)
        ffw.write_parts(ask, r.hello, ffw.spi_parts(m, entries), say=lambda s: None, clock=Clock())
        for name, a, d in ffw.spi_parts(m, entries):
            self.assertEqual(bytes(r.chip[a:a + len(d)]), d, name)
        self.assertTrue(r.stamped)

    def test_a_sector_that_is_right_already_is_left_alone(self):
        """UPD-21: only the sectors that differ are erased and written, and the chip ends the same either way."""
        old = bytes(i * 7 % 251 for i in range(3 * 4096 + 100))
        new = bytearray(old)
        new[4096 + 5] ^= 1
        parts = [("spi/x.bin", 0x090000, bytes(new))]
        fresh, r = FakeRadio(), FakeRadio()
        ffw.write_parts(fresh.ask, fresh.hello, parts, say=lambda s: None, clock=Clock())
        r.chip[0x090000:0x090000 + len(old)] = old
        ffw.write_parts(r.ask, r.hello, parts, say=lambda s: None, clock=Clock())
        self.assertEqual([a for op, a in r.ops if op == "erase"], [0x091000])
        self.assertTrue(all(0x091000 <= a < 0x092000 for _, a in r.ops))
        self.assertTrue(r.stamped)
        self.assertEqual(r.chip, fresh.chip)
        # nothing differs: nothing written but the stamp
        r.ops, r.stamped = [], False
        ffw.write_parts(r.ask, r.hello, parts, say=lambda s: None, clock=Clock())
        self.assertEqual((r.ops, r.stamped), ([], True))
        # bytes left past the part's end: that sector is written, so it ends erased there
        r.chip[0x093000 + 200] = 0
        ffw.write_parts(r.ask, r.hello, parts, say=lambda s: None, clock=Clock())
        self.assertEqual([a for op, a in r.ops if op == "erase"], [0x093000])
        self.assertEqual(r.chip, fresh.chip)

    def test_one_part_alone(self):
        """flash.py --parts-only --part airlines.bin: only that part is erased and written, then the stamp."""
        b, pub = make()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        parts = ffw.spi_parts(m, entries)
        self.assertEqual(ffw.pick(parts, None), parts)
        one = ffw.pick(parts, ["logo.bin"])
        self.assertEqual([n for n, _, _ in one], ["spi/logo.bin"])
        with self.assertRaises(ffw.Refused):
            ffw.pick(parts, ["airlines.bin"])
        r = FakeRadio()
        ffw.write_parts(r.ask, r.hello, one, say=lambda s: None, clock=Clock())
        self.assertEqual({a for op, a in r.ops if op == "erase"}, {0x240000})
        self.assertTrue(r.stamped)

    def test_the_writer_refuses_protected_ranges_itself(self):
        r = FakeRadio()
        for addr in (0x00F000, 0x300000, 0x000000, 0x00E000):
            with self.assertRaises(ffw.Refused):
                ffw.write_parts(r.ask, r.hello, [("spi/x.bin", addr, b"\0" * 10)], say=lambda s: None, clock=Clock())
        self.assertEqual(r.ops, [])

    def test_a_radio_waiting_for_its_data_move_gets_nothing(self):
        b, pub = make()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        r = FakeRadio(layouts=(3, 2))
        with self.assertRaises(ffw.Refused):
            ffw.write_parts(r.ask, r.hello, ffw.spi_parts(m, entries), say=lambda s: None, clock=Clock())
        self.assertEqual(r.ops, [])

    def mark(self, r, frm):
        rec = struct.pack("<IHHI", ffw.MARK_MAGIC, frm, 0, 0)
        r.chip[0x00E000:0x00E010] = rec + struct.pack("<I", zlib.crc32(rec))

    def test_parts_cut_before_their_stamp_are_written_again(self):
        """UPD-16: 255 with a mark that began from this layout: only the parts were cut; writing them finishes it."""
        b, pub = make()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        r = FakeRadio(layouts=(3, 255))
        self.mark(r, 3)
        ffw.write_parts(r.ask, r.hello, ffw.spi_parts(m, entries), say=lambda s: None, clock=Clock())
        self.assertTrue(r.stamped)

    def test_a_half_moved_radio_gets_nothing(self):
        """UPD-16: 255 with no mark, or a mark from another layout (a real move cut): Console's copy finishes it."""
        b, pub = make()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        for frm in (None, 2):
            r = FakeRadio(layouts=(3, 255))
            if frm is not None:
                self.mark(r, frm)
            with self.assertRaises(ffw.Refused):
                ffw.write_parts(r.ask, r.hello, ffw.spi_parts(m, entries), say=lambda s: None, clock=Clock())
            self.assertEqual([op for op in r.ops if op[0] != "read"], [])


# ---- format 2: every radio in one file (UPD-32 - UPD-35) ------------------------------------------------------------
import binx  # noqa: E402
import btf  # noqa: E402


def image(model, build=BUILD, n=0x2000):
    """A flat image the radio's bootloader takes: vectors, the model tag at 0x3E0 and 0x7E0, the build ID inside."""
    base = 0x08003000 if model == "rt950" else 0x08004000
    img = bytearray(b"\xa5" * n)
    struct.pack_into("<II", img, 0, 0x20018000, base + 0x401)
    for off in (0x3E0, 0x7E0):
        img[off:off + 16] = ffw.MODELS[model]["tag"] + bytes(4)
    img[0x1000:0x1000 + len(build)] = build.encode()
    return bytes(img)


def packed(model, build=BUILD):
    return btf.pack(image(model, build)) if model == "rt950" else binx.pack(image(model, build))


TEXT_RT = part(b"FTXT", b"rt950 text")
TEXT_RM = part(b"FTXT", b"rm08 text, longer")
LOGO = part(b"FLGO", b"\x00" * 100)
ROWS = b"AAAAL" + b"American Airlines".ljust(24, b"\0")
AIR = struct.pack("<4sHHI4x", b"FAIR", 1, 1, zlib.crc32(ROWS)) + ROWS
LANG = ffw.LANGUAGES[0], ffw.LANGUAGES[1] - ffw.LANGUAGES[0]


def radios(rm_logo_at=0x240000, langs=True, rm_build=BUILD, rt_build=BUILD):
    de, fr = part(b"FLNG", b"Deutsch"), part(b"FLNG", b"Francais")
    lang = [("de", "Deutsch", de, *LANG), ("fr", "Francais", fr, *LANG)] if langs else []
    return [
        {"model": "rt950", "build": rt_build, "kind": "tx", "mcu": packed("rt950", rt_build),
         "parts": [("text-en.bin", TEXT_RT, 0x090000, 0x10000), ("logo.bin", LOGO, 0x240000, 0x8000),
                   ("airlines.bin", AIR, 0x0C0000, 0x8000)], "languages": lang},
        {"model": "rm08", "build": rm_build, "kind": "rx", "mcu": packed("rm08", rm_build),
         "parts": [("text-en.bin", TEXT_RM, 0x090000, 0x10000), ("logo.bin", LOGO, rm_logo_at, 0x8000),
                   ("airlines.bin", AIR, 0x0C0000, 0x8000)], "languages": lang},
    ]


def make2(rs=None, sign=True, edit=None, extra=None, release=BUILD):
    """A format 2 file's bytes and the test key's public key text; `edit(manifest)` before signing."""
    m, contents = ffw.make_manifest2(rs or radios(), "0.9.0", release)
    if edit:
        edit(m)
    data = json.dumps(m).encode()
    sig, pub = ffw.minisign_sig(SEED, data)
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as z:
        z.writestr("manifest.json", data)
        if sign:
            z.writestr("manifest.minisig", sig)
        for f in m["files"]:
            z.writestr(f["file"], contents.get(f["file"], contents.get("spi/logo.bin")))
        for n, b in (extra or {}).items():
            z.writestr(n, b)
    return out.getvalue(), pub


def model_entry(m, model):
    return next(e for e in m["models"] if e["model"] == model)


class Combined(unittest.TestCase):
    def test_both_radios_check_and_each_gets_its_own(self):
        b, pub = make2()
        m, entries, signed = ffw.check(b, pubkey_text=pub)
        self.assertTrue(signed)
        self.assertEqual(ffw.models(m), ["rt950", "rm08"])
        rt, rm = ffw.plan(m, entries, "rt950"), ffw.plan(m, entries, "rm08")
        self.assertEqual((rt.mcu_file, rm.mcu_file), ("firmware/rt950.btf", "firmware/rm08.binX"))
        self.assertEqual(rt.mcu, packed("rt950"))
        self.assertEqual(rm.mcu, packed("rm08"))
        self.assertEqual([(n, a, d) for n, a, d in rt.parts],
                         [("spi/text-en.bin", 0x090000, TEXT_RT), ("spi/logo.bin", 0x240000, LOGO),
                          ("spi/airlines.bin", 0x0C0000, AIR)])
        self.assertEqual([d for _, _, d in rm.parts], [TEXT_RM, LOGO, AIR])
        self.assertIn("RM-08: build abc1234 (rx, layout 3", ffw.describe(m, True))

    def test_a_shared_part_is_stored_once_and_names_the_release(self):
        b, pub = make2()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        files = {f["file"]: f for f in m["files"]}
        self.assertEqual(files["spi/logo.bin"]["names"], "release")
        self.assertEqual(files["spi/airlines.bin"]["names"], "nothing")
        self.assertEqual({files[n]["names"] for n in files if "text-en" in n}, {"build"})
        self.assertEqual(sorted(n for n in files if "text-en" in n), ["spi/rm08/text-en.bin", "spi/rt950/text-en.bin"])
        self.assertEqual(len([n for n in entries if n.endswith("logo.bin")]), 1, "the logo once")
        self.assertEqual(model_entry(m, "rt950")["parts"][1]["file"], model_entry(m, "rm08")["parts"][1]["file"])
        total, per, shared = ffw.sizes(m)
        self.assertEqual(shared, len(LOGO) + len(AIR) + 2 * len(part(b"FLNG", b"Deutsch")) + 1)
        self.assertEqual(total, sum(len(v) for k, v in entries.items() if k not in ("manifest.json", "manifest.minisig")))
        self.assertLess(total, per["rt950"] + per["rm08"])
        # the same bytes stored twice: refused (a file is stored once)
        def twice(m):
            f = dict(next(f for f in m["files"] if f["file"] == "spi/logo.bin"), file="spi/logo2.bin")
            m["files"].append(f)
            model_entry(m, "rm08")["parts"][1]["file"] = "spi/logo2.bin"
        b, pub = make2(edit=twice)
        self.assertTrue(any("stored once" in p for p in problems(b, pub)))

    def test_a_shared_part_needs_the_release_every_radio_takes(self):
        """Today's firmware takes a part naming its own build only: a shared part naming the release is refused when
        a radio's build isn't the release; a part one radio uses must name that radio's build."""
        b, pub = make2(rs=radios(rm_build="def5678"))
        p = problems(b, pub)
        self.assertTrue(any("logo.bin" in x and "doesn't take" in x for x in p), p)
        # the RM-08's own text pack naming another build
        rs = radios()
        rs[1]["parts"][0] = ("text-en.bin", part(b"FTXT", b"rm08 text", build="zzz9999"), 0x090000, 0x10000)
        b, pub = make2(rs=rs)
        self.assertTrue(any("text-en.bin" in x and "doesn't name this build" in x for x in problems(b, pub)))
        # a shared part whose header names something else than the release
        b, pub = make2(release="rel0001")
        self.assertTrue(any("doesn't name the release" in x for x in problems(b, pub)))
        # "build" on a part two radios use
        def as_build(m):
            next(f for f in m["files"] if f["file"] == "spi/logo.bin")["names"] = "build"
        b, pub = make2(edit=as_build)
        self.assertTrue(any("one radio's part" in x for x in problems(b, pub)))

    def test_addresses_are_each_radios_own(self):
        b, pub = make2(rs=radios(rm_logo_at=0x250000))
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        self.assertEqual(dict((n, a) for n, a, _ in ffw.plan(m, entries, "rm08").parts)["spi/logo.bin"], 0x250000)
        self.assertEqual(dict((n, a) for n, a, _ in ffw.plan(m, entries, "rt950").parts)["spi/logo.bin"], 0x240000)
        self.assertEqual(len([n for n in entries if n.endswith("logo.bin")]), 1, "one logo, two places")
        r = FakeRadio()
        ffw.write_parts(r.ask, r.hello, ffw.plan(m, entries, "rm08").parts, say=lambda s: None, clock=Clock())
        self.assertEqual(bytes(r.chip[0x250000:0x250000 + len(LOGO)]), LOGO)
        self.assertEqual(r.chip[0x240000], 0xFF)

    def test_a_layout_per_radio(self):
        """The RM-08 on a later layout (here a made-up layout 4 whose part regions moved): its parts are checked
        against its own layout's regions, its install stamps its own layout, and the RT-950's stays on 3."""
        four = {"regions": [("text pack", (0x090000, 0x0A0000)), ("boot screens", (0x2C0000, 0x2E0000)),
                            ("airline table", ffw.AIRLINES), ("language packs", ffw.LANGUAGES)],
                "groups": {"language": ffw.LANGUAGES}, "min_flash": 8 << 20}
        saved = dict(ffw.LAYOUTS)
        try:
            ffw.LAYOUTS[4] = four
            rs = radios(rm_logo_at=0x2C0000)
            rs[1]["layout"] = 4
            b, pub = make2(rs=rs)
            m, entries, _ = ffw.check(b, pubkey_text=pub)
            rm = ffw.plan(m, entries, "rm08", flash_size=8 << 20)
            self.assertEqual((rm.layout, ffw.plan(m, entries, "rt950").layout), (4, 3))
            with self.assertRaises(ffw.Refused):
                ffw.plan(m, entries, "rm08", flash_size=4 << 20)   # layout 4 needs 8 MB here
            r = FakeRadio(layouts=(4, 4))
            ffw.write_parts(r.ask, r.hello, rm.parts, say=lambda s: None, clock=Clock(), layout=4)
            self.assertTrue(r.stamped)
            # the RM-08's layout 4 logo place is no part region on layout 3
            rs[0]["parts"][1] = ("logo.bin", LOGO, 0x2C0000, 0x8000)
            b, pub = make2(rs=rs)
            self.assertTrue(any("RT-950 Pro" in x and "outside the layout 3" in x for x in problems(b, pub)))
        finally:
            ffw.LAYOUTS.clear()
            ffw.LAYOUTS.update(saved)
        b, pub = make2(rs=rs)
        self.assertTrue(any("layout 4" in x for x in problems(b, pub)), "a layout this installer doesn't know")

    def test_a_language_is_chosen_and_only_it_is_written(self):
        b, pub = make2()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        none = ffw.plan(m, entries, "rm08")
        self.assertFalse(any("lang" in n for n, _, _ in none.parts), "English built in: no pack unless chosen")
        de = ffw.plan(m, entries, "rm08", language="de")
        self.assertEqual(de.parts[-1], ("spi/lang-de", ffw.LANGUAGES[0], part(b"FLNG", b"Deutsch")))
        self.assertEqual(len(de.parts), len(none.parts) + 1, "the chosen pack only")
        with self.assertRaises(ffw.Refused):
            ffw.plan(m, entries, "rm08", language="it")
        r = FakeRadio()
        ffw.write_parts(r.ask, r.hello, de.parts, say=lambda s: None, clock=Clock())
        self.assertEqual({a for op, a in r.ops if op == "erase"} & {ffw.LANGUAGES[0]}, {ffw.LANGUAGES[0]})
        # a pack outside the languages region, or a group the layout doesn't have
        def outside(m):
            model_entry(m, "rm08")["groups"][0]["options"][0]["addr"] = 0x240000
        b, pub = make2(edit=outside)
        self.assertTrue(any("outside the language region" in x for x in problems(b, pub)))
        def other(m):
            model_entry(m, "rm08")["groups"][0]["choose"] = "many"
        b, pub = make2(edit=other)
        self.assertTrue(any("choose one" in x for x in problems(b, pub)))

    def test_a_radio_the_file_has_nothing_for_is_refused(self):
        rs = radios()[:1]
        b, pub = make2(rs=rs)
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        with self.assertRaises(ffw.Refused) as e:
            ffw.plan(m, entries, "rm08")
        self.assertIn("nothing in this file for the RM-08", e.exception.problems[0])
        with self.assertRaises(ffw.Refused):
            ffw.plan(m, entries, "uv-k5")
        # a model the installer doesn't know, in the file
        def unknown(m):
            m["models"][0]["model"] = "uv-k5"
        b, pub = make2(edit=unknown)
        self.assertTrue(any("not a radio this installer knows" in x for x in problems(b, pub)))
        # too small a chip
        b, pub = make2()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        with self.assertRaises(ffw.Refused):
            ffw.plan(m, entries, "rm08", flash_size=2 << 20)
        self.assertEqual(ffw.plan(m, entries, "rm08", flash_size=4 << 20).model, "rm08")

    def test_a_format_1_file_still_installs_on_the_rt950_alone(self):
        b, pub = make()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        self.assertEqual(ffw.models(m), ["rt950"])
        p = ffw.plan(m, entries, "rt950")
        self.assertEqual((p.mcu_file, p.layout, p.build), ("firmware.btf", 3, BUILD))
        self.assertEqual([(n, a) for n, a, _ in p.parts], [("spi/text-en.bin", 0x090000), ("spi/logo.bin", 0x240000)])
        with self.assertRaises(ffw.Refused) as e:
            ffw.plan(m, entries, "rm08")
        self.assertIn("RT-950 Pro only", e.exception.problems[0])

    def test_forbidden_ranges_are_refused_per_radio_whatever_the_manifest_says(self):
        for addr, most, what in [(0x00F000, 0x1000, "calibration"), (0x00E000, 0x1000, "migration mark"),
                                 (0x000000, 0x1000, "layout header"), (0x300000, 0x1000, "update area"),
                                 (0x0E0000, 0x1000, "bootloader's fonts"), (0x15C000, 0x1000, "bootloader's fonts"),
                                 (0x010000, 0x1000, "outside"), (0x2C0000, 0x1000, "outside"),
                                 (0x091800, 0x1000, "sector")]:
            def edit(m, addr=addr, most=most):
                model_entry(m, "rm08")["parts"][1].update(addr=addr, max=most)
            b, pub = make2(edit=edit)
            p = problems(b, pub)
            self.assertTrue(any("RM-08" in x and what in x for x in p), f"0x{addr:06X}: {p}")
        # the installer's own plan checks again, and the writer too
        b, pub = make2()
        m, entries, _ = ffw.check(b, pubkey_text=pub)
        model_entry(m, "rm08")["parts"][0]["addr"] = 0x00F000
        with self.assertRaises(ffw.Refused):
            ffw.plan(m, entries, "rm08")

    def test_the_mcu_images_are_each_radios(self):
        def swap(m):
            model_entry(m, "rt950")["mcu"], model_entry(m, "rm08")["mcu"] = "firmware/rm08.binX", "firmware/rt950.btf"
        b, pub = make2(edit=swap)
        self.assertTrue(any("not a RT-950 Pro image" in x or "not an RM-08" in x or "not a RM-08" in x
                            for x in problems(b, pub)))
        rs = radios()
        rs[1]["mcu"] = packed("rm08", build="zzz9999")
        b, pub = make2(rs=rs)
        self.assertTrue(any("doesn't carry build" in x for x in problems(b, pub)))
        rs = radios()
        rs[1]["mcu"] = binx.crypt(binx.pad(image("rt950").replace(b"RT-950      ", b"C8000       ", 1)))
        b, pub = make2(rs=rs)
        self.assertTrue(problems(b, pub), "an RT-950 image packed as a .binX")

    def test_one_signature_over_the_manifest_and_every_file_checked(self):
        b, pub = make2(sign=False)
        self.assertIn("unsigned", problems(b, pub)[0])
        self.assertEqual(problems(b, pub, dev=True), [])
        b, pub = make2(extra={"spi/evil.bin": b"x"})
        self.assertTrue(any("doesn't list" in p for p in problems(b, pub)))
        b, pub = make2()
        z = zipfile.ZipFile(io.BytesIO(b))
        out = io.BytesIO()
        with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as w:
            for i in z.infolist():
                d = z.read(i)
                if i.filename == "spi/logo.bin":
                    d = d[:-1] + b"\x01"
                w.writestr(i.filename, d)
        self.assertTrue(any("SHA-256" in p for p in problems(out.getvalue(), pub)))

    def test_the_combine_tool_writes_a_file_check_takes(self):
        with tempfile.TemporaryDirectory() as d:
            rs = []
            for r in radios():
                pd = os.path.join(d, r["model"])
                os.mkdir(pd)
                for n, body, a, most in r["parts"]:
                    open(os.path.join(pd, n), "wb").write(body)
                json.dump([{"file": n, "addr": a, "max": most} for n, _, a, most in r["parts"]],
                          open(os.path.join(pd, "parts.json"), "w"))
                mcu = os.path.join(d, r["model"] + ffw.MODELS[r["model"]]["mcu"])
                open(mcu, "wb").write(r["mcu"])
                rs.append({**r, "parts": ffw.read_parts_dir(pd), "languages": []})
            out = os.path.join(d, "all.ffw")
            m = ffw.combine(out, rs, "0.9.0", BUILD)
            with zipfile.ZipFile(out) as z:
                self.assertEqual(z.infolist()[0].filename, "manifest.json")
                self.assertTrue(all(i.compress_type == zipfile.ZIP_STORED for i in z.infolist()))
            sig, pub = ffw.minisign_sig(SEED, ffw.read(open(out, "rb"))[0])
            ffw.add_sig(out, sig)
            m2, _, signed = ffw.check(open(out, "rb"), pubkey_text=pub)
            self.assertTrue(signed)
            self.assertEqual(m, m2)


if __name__ == "__main__":
    unittest.main()
