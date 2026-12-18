"""binx.py: the RM-08's .binX transform and `pack` for our own images.

    python3 -m unittest discover -s tools/tests

The stock check runs only where the stock files are (~/Code/rm08: RM08_V0.14_261118.zip and the decoded image);
nothing from them is in the repository."""
import os
import random
import struct
import sys
import unittest
import zipfile

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import binx  # noqa: E402

STOCK_ZIP = os.path.expanduser("~/Code/rm08/RM08_V0.14_261118.zip")
STOCK_BIN = os.path.expanduser("~/Code/rm08/RM08_V0.14_decoded.bin")


def image(n=20_000, seed=1):
    r = random.Random(seed)
    raw = bytearray(r.randrange(256) for _ in range(n))
    struct.pack_into("<II", raw, 0, 0x20018000, binx.APP_BASE + 0x801)
    for off in binx.TAG_OFFS:
        raw[off:off + 16] = binx.TAG + bytes(4)
    return bytes(raw)


class Transform(unittest.TestCase):
    def test_its_own_inverse(self):
        for n in (0, 0x7FF, 0x800, 0x900, 5000, 123_457):
            x = bytes(random.Random(n).randrange(256) for _ in range(n))
            self.assertEqual(binx.crypt(binx.crypt(x)), x)

    def test_header_and_skip_rule(self):
        x = bytes(range(256)) * 40
        y = binx.crypt(x)
        self.assertEqual(y[:0x800], x[:0x800])
        for i in range(0x800, len(x) - binx.PLAIN_TAIL):
            if x[i] in (0x00, 0xFF):
                self.assertEqual(y[i], x[i])


class Pack(unittest.TestCase):
    def test_pack_pads_and_round_trips(self):
        raw = image()
        enc = binx.pack(raw)
        self.assertGreaterEqual(len(enc) - len(raw), binx.PAD_MIN)
        self.assertEqual(len(enc) % binx.PACKET, 0)
        dec = binx.crypt(enc)
        self.assertEqual(dec[:len(raw)], raw)
        self.assertEqual(set(dec[len(raw):]), {0xFF})
        # the 0xFF tail is the same plain or encoded, so the tail rule doesn't matter
        self.assertEqual(binx.crypt(enc, plain_tail=0), dec)

    def test_pack_refuses_a_wrong_tag(self):
        raw = bytearray(image())
        raw[0x7E0:0x7E5] = b"RT-95"
        with self.assertRaises(ValueError):
            binx.pack(bytes(raw))

    def test_pack_refuses_bad_vectors(self):
        raw = bytearray(image())
        struct.pack_into("<I", raw, 4, 0x08000101)  # into the bootloader
        with self.assertRaises(ValueError):
            binx.pack(bytes(raw))


@unittest.skipUnless(os.path.exists(STOCK_ZIP) and os.path.exists(STOCK_BIN), "stock V0.14 files not here")
class Stock(unittest.TestCase):
    def test_v014_decodes_byte_for_byte(self):
        with zipfile.ZipFile(STOCK_ZIP) as z:
            name = next(n for n in z.namelist() if n.endswith(".binX"))
            enc = z.read(name)
        with open(STOCK_BIN, "rb") as f:
            ref = f.read()
        self.assertEqual(binx.crypt(enc), ref)
        self.assertEqual(binx.crypt(ref), enc)
        self.assertEqual(binx.check_image(ref), [])


if __name__ == "__main__":
    unittest.main()
