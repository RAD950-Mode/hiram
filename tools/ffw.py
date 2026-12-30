#!/usr/bin/env python3
"""Ferrite's update file, `.ffw` (decision 335; manual UPD-20 - UPD-24, UPD-32 - UPD-36): one file per update.

    python3 tools/ffw.py pack OUT.ffw --btf target/ferrite-tx.btf --parts target/parts --kind tx   # one radio (format 1)
    python3 tools/ffw.py combine OUT.ffw --release ID --version V \
        --model rt950 target/ferrite-tx.btf target/parts/ferrite-tx tx \
        --model rm08 target/ferrite-rm08.binX target/parts/ferrite-rm08 rx [--languages DIR]  # both radios (format 2)
    python3 tools/ffw.py check FILE.ffw [--dev-unsigned] [--model rm08] [--language de]  # the installers' checks
    python3 tools/ffw.py sizes FILE.ffw                     # the whole file, each radio's share, what they share
    python3 tools/ffw.py manifest FILE.ffw > manifest.json  # the bytes the release key signs
    python3 tools/ffw.py add-sig FILE.ffw manifest.minisig  # put the signature in (CI)
    python3 tools/ffw.py build-id IMAGE.bin                 # the build ID a firmware image carries

The file is a zip. Its first entry, stored uncompressed, is `manifest.json`; then `manifest.minisig` when signed (the
release key's minisign signature over the manifest's bytes), then the files the manifest lists. Every entry is stored,
so any zip reader, a browser's included, opens it without inflating.

**Format `ferrite-update-1`** (one radio, the RT-950 Pro): the build ID, version, model (`RT-950`), build kind, the
SPI flash layout it needs, and every file with its size, SHA-256 and target (`mcu` for `firmware.btf`; `spi` with the
address and the most it may take for each `spi/` part).

**Format `ferrite-update-2`** (UPD-32: every radio in one file): the version, the release ID, `models` (one entry a
radio: its model (`rt950`, `rm08`: ferrite_core::model's slug), its build ID, build kind, layout version, the least
SPI flash it needs (`min_flash`), its MCU image (`firmware/rt950.btf`, `firmware/rm08.binX`), its parts each with
this radio's own address and maximum, and its optional groups (`language`: choose one, into the LANGUAGES region))
and `files`: every file once, with its size and SHA-256, no two with the same SHA-256 (a part both radios use is
stored once and named by both). Each SPI file says what its header names (`names`): `build` (one radio's part, its
header naming that radio's build), `release` (a part shared by several radios, its header naming the manifest's
release, which every radio using it must take: today a release is built from one commit, so every radio's build ID
is the release ID), or `nothing` (the airline table, checked by its own header).

Installing (`flash.py`, `rm08.py install`, Console): the signature and every hash are checked first, every radio's
entries whole (a file with any bad entry is refused, whichever radio is connected); an unsigned file only with an
explicit developer flag (`--dev-unsigned`). Then the installer takes the connected radio's entry ([`plan`]: refused
when the file has none for it, or the radio's SPI flash is smaller than its `min_flash`): the backup, the MCU image,
then the SPI parts (and the chosen language pack, if any) over the link's raw write (LINK-60). A part aimed at
calibration (0x00F000-0x00FFFF), the update area (0x300000 up), the layout header, the migration mark or the stock
bootloader's fonts (0x0E0000-0x15CFFF), or outside the regions its layout lets parts use, is refused whatever the
manifest says (UPD-24). Every part names its radio's build or the release in its header, except the airline table
(`airlines.bin` at 0x0C0000, ACARS-6, decision 495): the same for every build, it is checked by its own header (magic
`FAIR`, count, CRC-32 of the rows) so Console can write a newer list to any build. Format 1 files still install
(read as one RT-950 Pro entry).
"""
import argparse
import base64
import hashlib
import io
import json
import os
import re
import struct
import sys
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FORMAT = "ferrite-update-1"
FORMAT2 = "ferrite-update-2"  # UPD-32: every radio in one file
MODEL = "RT-950"          # format 1's model: the tag the bootloader checks (btf.MODEL_OFF)
LAYOUT = 3                # crates/ferrite-core/src/layout.rs LAYOUT_VERSION
# The radios a format 2 file may carry (ferrite_core::model: slug, link id, the bootloader's tag), each with its MCU
# image's file type. The tag is checked in the image itself.
MODELS = {"rt950": {"name": "RT-950 Pro", "id": 1, "tag": b"RT-950      ", "mcu": ".btf"},
          "rm08": {"name": "RM-08", "id": 2, "tag": b"C8000       ", "mcu": ".binX"}}
BINX_MAX = 0x080F0000 - 0x08004000  # the RM-08: 960 KB of flash less its 16 KB bootloader (tools/binx.py)
PUBKEY = os.path.join(ROOT, "minisign.pub")
# A Ferrite image's limit (948 KB, below 0x080F0000: btf.FERRITE_MAX, ferrite#523; the bootloader's own is 0xFD000),
# plus the BTF's own header block. An update file only ever carries a Ferrite image.
BTF_MAX = 0xED000 + 0x400
SECTOR = 0x1000

# UPD-24: never written, whatever a manifest says (layout.rs: CALIBRATION, UPDATE_AREA, LAYOUT_HEADER, MIGRATE_MARK).
CALIBRATION = (0x00F000, 0x010000)
UPDATE_AREA = (0x300000, 0x400000)
LAYOUT_HEADER = (0x000000, 0x001000)
MIGRATE_MARK = (0x00E000, 0x00F000)
BOOT_FONTS = (0x0E0000, 0x15D000)  # layout.rs BOOT_FONTS: the stock bootloader's update-screen font, both radios
FORBIDDEN = [("calibration", CALIBRATION), ("the update area", UPDATE_AREA), ("the layout header", LAYOUT_HEADER),
             ("the migration mark", MIGRATE_MARK), ("the bootloader's fonts", BOOT_FONTS)]
# The layout 3 regions SPI parts may go in (layout.rs): the text pack, the dictionary, the airline table, language
# packs, boot screens, fonts.
AIRLINES = (0x0C0000, 0x0C8000)  # layout.rs AIRLINES: the airline table (ACARS-6), its own header, no build's
PART_REGIONS = [("text pack", (0x090000, 0x0A0000)), ("dictionary", (0x0B0000, 0x0C0000)), ("airline table", AIRLINES),
                ("language packs", (0x210000, 0x240000)),
                ("boot screens", (0x240000, 0x280000)), ("fonts", (0x280000, 0x2C0000))]
LANGUAGES = (0x210000, 0x240000)  # layout.rs LANGUAGES: one language pack at a time beside the built-in English
# The layouts this installer knows (UPD-24's regions are the layout's): the regions parts may use, where each optional
# group goes, and the least SPI flash a radio needs for it (layout 3 tiles the chip to 4 MB).
LAYOUTS = {3: {"regions": PART_REGIONS, "groups": {"language": LANGUAGES}, "min_flash": 4 << 20}}
PART_HEADER = 32
PART_FORMAT = 1


class Refused(Exception):
    """The file is not one to install: the problems, one a line."""

    def __init__(self, problems):
        super().__init__("\n".join(problems))
        self.problems = problems


# ---- the safety rule (UPD-24) -----------------------------------------------------------------------------------
def spi_target_problem(name, addr, size, most, layout=LAYOUT):
    """Why a part may not be written there (None: it may). Checked against fixed ranges, never the manifest's: the
    forbidden ones on every layout, then the regions `layout` lets parts use."""
    if not isinstance(addr, int) or not isinstance(size, int) or not isinstance(most, int) or addr < 0 or size <= 0:
        return f"{name}: no valid address and size"
    if size > most:
        return f"{name}: {size} bytes, more than its {most}"
    end = addr + max(size, most)
    for what, (a, b) in FORBIDDEN:
        if addr < b and end > a:
            return f"{name}: aimed at {what} (0x{addr:06X}-0x{end - 1:06X}): refused whatever the manifest says"
    if addr % SECTOR:
        return f"{name}: 0x{addr:06X} is not on a 4 KB sector"
    if layout not in LAYOUTS:
        return f"{name}: layout {layout!r}, which this installer doesn't know"
    for _, (a, b) in LAYOUTS[layout]["regions"]:
        if a <= addr and end <= b:
            return None
    return f"{name}: 0x{addr:06X}-0x{end - 1:06X} is outside the layout {layout} regions parts may use"


# ---- minisign (Ed25519; pure Python, RFC 8032's reference) ---------------------------------------------------------
_P = 2 ** 255 - 19
_L = 2 ** 252 + 27742317777372353535851937790883648493
_D = -121665 * pow(121666, _P - 2, _P) % _P
_SQRT_M1 = pow(2, (_P - 1) // 4, _P)


def _add(a, b):
    x1, y1, z1, t1 = a
    x2, y2, z2, t2 = b
    A, B = (y1 - x1) * (y2 - x2) % _P, (y1 + x1) * (y2 + x2) % _P
    C, Dd = t1 * 2 * _D * t2 % _P, z1 * 2 * z2 % _P
    E, F, G, H = B - A, Dd - C, Dd + C, B + A
    return E * F % _P, G * H % _P, F * G % _P, E * H % _P


def _mul(s, pt):
    q = (0, 1, 1, 0)
    while s > 0:
        if s & 1:
            q = _add(q, pt)
        pt = _add(pt, pt)
        s >>= 1
    return q


def _equal(a, b):
    x1, y1, z1, _ = a
    x2, y2, z2, _ = b
    return (x1 * z2 - x2 * z1) % _P == 0 and (y1 * z2 - y2 * z1) % _P == 0


def _recover_x(y, sign):
    if y >= _P:
        return None
    x2 = (y * y - 1) * pow(_D * y * y + 1, _P - 2, _P)
    if x2 == 0:
        return None if sign else 0
    x = pow(x2, (_P + 3) // 8, _P)
    if (x * x - x2) % _P:
        x = x * _SQRT_M1 % _P
    if (x * x - x2) % _P:
        return None
    if (x & 1) != sign:
        x = _P - x
    return x


_GY = 4 * pow(5, _P - 2, _P) % _P
_G = (_recover_x(_GY, 0), _GY, 1, _recover_x(_GY, 0) * _GY % _P)


def _decompress(s):
    if len(s) != 32:
        return None
    y = int.from_bytes(s, "little")
    sign, y = y >> 255, y & ((1 << 255) - 1)
    x = _recover_x(y, sign)
    return None if x is None else (x, y, 1, x * y % _P)


def _compress(pt):
    x, y, z, _ = pt
    zi = pow(z, _P - 2, _P)
    x, y = x * zi % _P, y * zi % _P
    return int.to_bytes(y | ((x & 1) << 255), 32, "little")


def ed25519_verify(public, msg, sig):
    if len(public) != 32 or len(sig) != 64:
        return False
    a, r = _decompress(public), _decompress(sig[:32])
    s = int.from_bytes(sig[32:], "little")
    if a is None or r is None or s >= _L:
        return False
    h = int.from_bytes(hashlib.sha512(sig[:32] + public + msg).digest(), "little") % _L
    return _equal(_mul(s, _G), _add(r, _mul(h, a)))


def ed25519_sign(seed, msg):
    """For the tests' throwaway key only (releases are signed with minisign itself)."""
    h = hashlib.sha512(seed).digest()
    a = int.from_bytes(h[:32], "little")
    a &= (1 << 254) - 8
    a |= 1 << 254
    public = _compress(_mul(a, _G))
    r = int.from_bytes(hashlib.sha512(h[32:] + msg).digest(), "little") % _L
    rs = _compress(_mul(r, _G))
    k = int.from_bytes(hashlib.sha512(rs + public + msg).digest(), "little") % _L
    return rs + int.to_bytes((r + k * a) % _L, 32, "little"), public


def read_pubkey(text):
    """A minisign public key (the file's text or its base64 line): (key ID, Ed25519 key)."""
    lines = [ln.strip() for ln in text.strip().splitlines() if ln.strip() and not ln.startswith("untrusted comment:")]
    raw = base64.b64decode(lines[-1])
    if len(raw) != 42 or raw[:2] != b"Ed":
        raise ValueError("not a minisign public key")
    return raw[2:10], raw[10:]


def minisign_verify(pubkey_text, data, sig_text):
    """Problems with a minisign signature over `data` (empty: good)."""
    key_id, pk = read_pubkey(pubkey_text)
    lines = sig_text.decode("utf-8", "replace").splitlines() if isinstance(sig_text, bytes) else sig_text.splitlines()
    if len(lines) < 4 or not lines[0].startswith("untrusted comment:") or not lines[2].startswith("trusted comment: "):
        return ["manifest.minisig is not a minisign signature"]
    try:
        raw, glob = base64.b64decode(lines[1]), base64.b64decode(lines[3])
    except ValueError:
        return ["manifest.minisig is not a minisign signature"]
    if len(raw) != 74 or len(glob) != 64:
        return ["manifest.minisig is not a minisign signature"]
    alg, kid, sig = raw[:2], raw[2:10], raw[10:]
    if kid != key_id:
        return [f"signed with key {kid[::-1].hex().upper()}, not the release key {key_id[::-1].hex().upper()}"]
    if alg == b"ED":
        msg = hashlib.blake2b(data, digest_size=64).digest()
    elif alg == b"Ed":
        msg = data
    else:
        return ["manifest.minisig: unknown signature algorithm"]
    if not ed25519_verify(pk, msg, sig):
        return ["the signature doesn't match the manifest: a changed or damaged file"]
    if not ed25519_verify(pk, sig + lines[2][len("trusted comment: "):].encode(), glob):
        return ["the signature's trusted comment was changed"]
    return []


def minisign_sig(seed, data, comment="test"):
    """A minisign signature (prehashed) with a throwaway key, and its public key's text: the tests'."""
    key_id = b"\x01\x02\x03\x04\x05\x06\x07\x08"
    sig, pk = ed25519_sign(seed, hashlib.blake2b(data, digest_size=64).digest())
    glob, _ = ed25519_sign(seed, sig + comment.encode())
    text = (f"untrusted comment: signature from a test key\n{base64.b64encode(b'ED' + key_id + sig).decode()}\n"
            f"trusted comment: {comment}\n{base64.b64encode(glob).decode()}\n")
    pub = f"untrusted comment: test key\n{base64.b64encode(b'Ed' + key_id + pk).decode()}\n"
    return text.encode(), pub


# ---- the file ----------------------------------------------------------------------------------------------------
def sha256(b):
    return hashlib.sha256(b).hexdigest()


def part_header(b):
    """An SPI part's header (ferrite_core::part): (magic, format, build ID, body length, CRC), or None."""
    if len(b) < PART_HEADER:
        return None
    magic, fmt, _, build, n, crc = struct.unpack("<4sHH16sII", b[:PART_HEADER])
    return magic.decode("latin-1"), fmt, build.rstrip(b"\0").decode("latin-1"), n, crc


def airline_rows(b):
    """The airline table's row count (ferrite_core::airlines::check_table): its header (magic FAIR, version 1, count,
    CRC-32 of the rows), its size exactly the header and the rows. None when it isn't one."""
    import zlib
    if len(b) < 16:
        return None
    magic, ver, n, crc = struct.unpack("<4sHHI", b[:12])
    if magic != b"FAIR" or ver != 1 or n == 0 or len(b) != 16 + 29 * n or zlib.crc32(b[16:]) != crc:
        return None
    return n


def make_manifest(btf, parts, kind, build, version, model=MODEL, layout=LAYOUT):
    """The manifest for an image and its parts ([(name, bytes, addr, most)])."""
    files = [{"file": "firmware.btf", "target": "mcu", "size": len(btf), "sha256": sha256(btf), "max": BTF_MAX}]
    for name, b, addr, most in parts:
        files.append({"file": f"spi/{name}", "target": "spi", "addr": addr, "max": most, "size": len(b),
                      "sha256": sha256(b)})
    return {"format": FORMAT, "build": build, "version": version, "model": model, "kind": kind, "layout": layout,
            "files": files}


def write(path, manifest, contents, minisig=None):
    """The zip: manifest.json first and stored, then the signature, firmware.btf and the parts (all stored)."""
    data = json.dumps(manifest, indent=1).encode() + b"\n"
    tmp = path + ".tmp"
    with zipfile.ZipFile(tmp, "w", zipfile.ZIP_STORED) as z:
        z.writestr(zipfile.ZipInfo("manifest.json", (2026, 1, 1, 0, 0, 0)), data)
        if minisig is not None:
            z.writestr(zipfile.ZipInfo("manifest.minisig", (2026, 1, 1, 0, 0, 0)), minisig)
        for f in manifest["files"]:
            z.writestr(zipfile.ZipInfo(f["file"], (2026, 1, 1, 0, 0, 0)), contents[f["file"]])
    os.replace(tmp, path)
    return data


def pack(path, btf_path, parts_dir, kind, build, version):
    def slurp(path):
        with open(path, "rb") as f:
            return f.read()
    btf = slurp(btf_path)
    parts = []
    if parts_dir:
        for p in json.loads(slurp(os.path.join(parts_dir, "parts.json"))):
            parts.append((p["file"], slurp(os.path.join(parts_dir, p["file"])), p["addr"], p["max"]))
    m = make_manifest(btf, parts, kind, build, version)
    contents = {"firmware.btf": btf, **{f"spi/{n}": b for n, b, _, _ in parts}}
    write(path, m, contents)
    return m


def read(path_or_bytes):
    """The manifest's bytes, the signature (or None) and every entry's bytes; problems with the container raise."""
    src = io.BytesIO(path_or_bytes) if isinstance(path_or_bytes, (bytes, bytearray)) else path_or_bytes
    try:
        z = zipfile.ZipFile(src)
    except zipfile.BadZipFile:
        raise Refused(["not a .ffw file (not a zip)"])
    infos = z.infolist()
    if not infos or infos[0].filename != "manifest.json" or infos[0].compress_type != zipfile.ZIP_STORED:
        raise Refused(["not a .ffw file: its first entry must be manifest.json, stored"])
    try:
        entries = {i.filename: z.read(i) for i in infos}
    except (zipfile.BadZipFile, ValueError, NotImplementedError, OSError) as e:
        raise Refused([f"a damaged .ffw file ({e})"])
    return entries["manifest.json"], entries.get("manifest.minisig"), entries


def check(path_or_bytes, dev_unsigned=False, pubkey_text=None):
    """Everything the installers check before writing anything (UPD-21, UPD-24, UPD-33): the manifest, the signature,
    every file's size and SHA-256, the parts' headers and targets, every radio's entries in a format 2 file. Returns
    (manifest, entries, signed); raises Refused."""
    mbytes, sig, entries = read(path_or_bytes)
    problems = []
    try:
        m = json.loads(mbytes)
    except ValueError:
        raise Refused(["manifest.json isn't JSON"])
    if not isinstance(m, dict) or m.get("format") not in (FORMAT, FORMAT2):
        raise Refused([f"format {m.get('format') if isinstance(m, dict) else None!r}: this installer reads {FORMAT} "
                       f"and {FORMAT2}"])
    if sig is None:
        if not dev_unsigned:
            problems.append("unsigned: only a release (signed with the release key) installs; a local build needs "
                            "the developer flag (--dev-unsigned)")
    else:
        if pubkey_text is None:
            pubkey_text = open(PUBKEY).read()
        problems += minisign_verify(pubkey_text, mbytes, sig)
    problems += (check_v1 if m["format"] == FORMAT else check_v2)(m, entries)
    if problems:
        raise Refused(problems)
    return m, entries, sig is not None


def check_v1(m, entries):
    """Format 1's own checks: one RT-950 Pro image and its parts."""
    problems = []
    if m.get("model") != MODEL:
        problems.append(f"for model {m.get('model')!r}, not this radio ({MODEL})")
    files = m.get("files") or []
    if not any(f.get("file") == "firmware.btf" and f.get("target") == "mcu" for f in files):
        problems.append("no firmware.btf in the manifest")
    listed = {"manifest.json", "manifest.minisig"}
    for f in files:
        name = f.get("file", "?")
        listed.add(name)
        b = entries.get(name)
        if b is None:
            problems.append(f"{name}: in the manifest, not in the file")
            continue
        if len(b) != f.get("size") or sha256(b) != f.get("sha256"):
            problems.append(f"{name}: its size or SHA-256 doesn't match the manifest: a changed or damaged file")
            continue
        if f.get("target") == "mcu":
            if name != "firmware.btf" or len(b) > f.get("max", 0) or len(b) > BTF_MAX:
                problems.append(f"{name}: not an MCU image this bootloader takes")
        elif f.get("target") == "spi":
            why = spi_target_problem(name, f.get("addr"), len(b), f.get("max", 0))
            if why:
                problems.append(why)
                continue
            if AIRLINES[0] <= f.get("addr") < AIRLINES[1]:
                if airline_rows(b) is None:
                    problems.append(f"{name}: not an airline table (its header, size or CRC)")
                continue
            h = part_header(b)
            if h is None or h[1] != PART_FORMAT or h[2] != m.get("build") or h[3] + PART_HEADER != len(b):
                problems.append(f"{name}: its header doesn't name this build ({m.get('build')})")
        else:
            problems.append(f"{name}: unknown target {f.get('target')!r}")
    extra = sorted(set(entries) - listed)
    if extra:
        problems.append(f"files the manifest doesn't list: {', '.join(extra)}")
    return problems


def mcu_problem(model, name, b, build):
    """Why a radio's MCU image can't go to its bootloader (None: it can): its file type, size, the model tag in the
    image itself and the build ID the image carries (so the parts naming that build are this image's)."""
    import binx
    import btf
    want = MODELS[model]
    if not name.startswith("firmware/") or not name.endswith(want["mcu"]):
        return f"{name}: not a {want['name']} image (firmware/*{want['mcu']})"
    try:
        if want["mcu"] == ".btf":
            if len(b) > BTF_MAX:
                return f"{name}: {len(b)} bytes, more than the bootloader takes"
            img = btf.unpack(b)[0]
            bad = btf.check_image(img, btf.BOOT_MAX)
        else:
            if len(b) > BINX_MAX or len(b) % binx.PACKET:
                return f"{name}: {len(b)} bytes, not whole 56-byte packets inside the RM-08's 944 KB"
            img = binx.crypt(b)
            bad = binx.check_image(img)
    except (ValueError, struct.error, IndexError) as e:
        return f"{name}: not a {want['name']} image ({e})"
    if bad:
        return f"{name}: " + "; ".join(bad)
    if img[btf.MODEL_OFF:btf.MODEL_OFF + 12] != want["tag"]:
        return f"{name}: its model tag isn't the {want['name']}'s"
    if not build or build.encode() not in img:
        return f"{name}: the image doesn't carry build {build!r}"
    return None


def check_v2(m, entries):
    """Format 2's own checks (UPD-32 - UPD-35): every file once and as listed; every radio's entry, its image, its
    parts' and options' targets on its own layout; what each SPI file's header names against who uses it."""
    problems = []
    release, models, files = m.get("release"), m.get("models"), m.get("files")
    if not isinstance(release, str) or not 0 < len(release) <= 16:
        problems.append(f"release {release!r}: not a build ID (1-16 characters)")
    if not isinstance(models, list) or not models or not isinstance(files, list):
        return problems + ["no radios or no files in the manifest"]
    byname, seen_sha = {}, {}
    for f in files:
        name = f.get("file") if isinstance(f, dict) else None
        if not isinstance(name, str) or not name.startswith(("firmware/", "spi/")) or name in byname:
            problems.append(f"{name!r}: not a file name this format takes (firmware/ or spi/, each once)")
            continue
        byname[name] = f
        b = entries.get(name)
        if b is None:
            problems.append(f"{name}: in the manifest, not in the file")
            continue
        if len(b) != f.get("size") or sha256(b) != f.get("sha256"):
            problems.append(f"{name}: its size or SHA-256 doesn't match the manifest: a changed or damaged file")
            continue
        if f["sha256"] in seen_sha:
            problems.append(f"{name}: the same bytes as {seen_sha[f['sha256']]}: a file is stored once")
        seen_sha[f["sha256"]] = name
        if name.startswith("spi/") and f.get("names") not in ("build", "release", "nothing"):
            problems.append(f"{name}: names {f.get('names')!r}: build, release or nothing")
    extra = sorted(set(entries) - set(byname) - {"manifest.json", "manifest.minisig"})
    if extra:
        problems.append(f"files the manifest doesn't list: {', '.join(extra)}")
    used = {}   # SPI file -> [(model, its build, addr)]
    mcus = set()
    seen_models = set()
    for e in models:
        model = e.get("model") if isinstance(e, dict) else None
        if model not in MODELS or model in seen_models:
            problems.append(f"model {model!r}: not a radio this installer knows ({', '.join(MODELS)}), or twice")
            continue
        seen_models.add(model)
        who = MODELS[model]["name"]
        ui = e.get("ui")
        if ui is not None and not (isinstance(ui, str) and re.fullmatch(r"[a-z][a-z0-9]{0,15}", ui)):
            problems.append(f"{who}: flavour (ui) {ui!r} is not a lower-case slug (UPD-37)")
        build, layout = e.get("build"), e.get("layout")
        if not isinstance(build, str) or not 0 < len(build) <= 16:
            problems.append(f"{who}: build {build!r} is not a build ID")
            continue
        if layout not in LAYOUTS:
            problems.append(f"{who}: layout {layout!r}, which this installer doesn't know")
            continue
        mf = e.get("min_flash")
        if not isinstance(mf, int) or mf < LAYOUTS[layout]["min_flash"]:
            problems.append(f"{who}: min_flash {mf!r}, less than layout {layout} needs")
        mcu = e.get("mcu")
        if mcu not in byname or not str(mcu).startswith("firmware/"):
            problems.append(f"{who}: its MCU image {mcu!r} isn't in the file")
        elif mcu in mcus:
            problems.append(f"{who}: {mcu} is another radio's MCU image")
        else:
            mcus.add(mcu)
            if mcu in entries and sha256(entries[mcu]) == byname[mcu].get("sha256"):
                why = mcu_problem(model, mcu, entries[mcu], build)
                if why:
                    problems.append(why)
        targets = []   # (addr, end, name): a radio's parts may not overlap each other
        refs = [(r, "part") for r in e.get("parts") or []]
        for g in e.get("groups") or []:
            if not isinstance(g, dict) or g.get("group") not in LAYOUTS[layout]["groups"] or g.get("choose") != "one":
                problems.append(f"{who}: group {g.get('group') if isinstance(g, dict) else g!r}: not a group layout "
                                f"{layout} has (language, choose one)")
                continue
            opts = g.get("options") or []
            codes = [o.get("option") for o in opts if isinstance(o, dict)]
            if not opts or len(set(codes)) != len(opts) or not all(isinstance(c, str) and c for c in codes):
                problems.append(f"{who}: group {g['group']}: its options must be named, each once")
                continue
            refs += [(o, g["group"]) for o in opts]
        for r, what in refs:
            name = r.get("file") if isinstance(r, dict) else None
            label = r.get("part") or r.get("option") if isinstance(r, dict) else None
            if name not in byname or not name.startswith("spi/") or not label:
                problems.append(f"{who}: {what} {label!r}: its file {name!r} isn't an SPI file in the file")
                continue
            f, b = byname[name], entries.get(name)
            if b is None or sha256(b) != f.get("sha256"):
                continue   # already said
            addr, most = r.get("addr"), r.get("max", 0)
            why = spi_target_problem(f"{who}: {name}", addr, len(b), most, layout)
            if why:
                problems.append(why)
                continue
            end = addr + max(len(b), most)
            if what != "part":
                lo, hi = LAYOUTS[layout]["groups"][what]
                if not (lo <= addr and end <= hi):
                    problems.append(f"{who}: {name}: a {what} pack outside the {what} region (0x{lo:06X}-0x{hi - 1:06X})")
                    continue
            for a2, e2, n2 in targets:   # a radio's parts never overlap, nor a pack its parts (packs: one written)
                if addr < e2 and end > a2:
                    problems.append(f"{who}: {name} and {n2} overlap")
            if what == "part":
                targets.append((addr, end, name))
            used.setdefault(name, []).append((model, build, addr))
    for name, f in byname.items():
        if not name.startswith("spi/"):
            if name not in mcus:
                problems.append(f"{name}: no radio's MCU image")
            continue
        b = entries.get(name)
        if b is None or sha256(b) != f.get("sha256"):
            continue
        users = used.get(name)
        if not users:
            problems.append(f"{name}: no radio uses it")
            continue
        names = f.get("names")
        if names == "nothing":
            if any(not AIRLINES[0] <= a < AIRLINES[1] for _, _, a in users) or airline_rows(b) is None:
                problems.append(f"{name}: names nothing, but isn't the airline table (its place, header, size or CRC)")
            continue
        h = part_header(b)
        if h is None or h[1] != PART_FORMAT or h[3] + PART_HEADER != len(b):
            problems.append(f"{name}: not a part (its header)")
            continue
        if names == "build":
            if len({mdl for mdl, _, _ in users}) != 1:
                problems.append(f"{name}: one radio's part (names build), used by {', '.join(sorted({u[0] for u in users}))}")
            elif h[2] != users[0][1]:
                problems.append(f"{name}: its header doesn't name this build ({users[0][1]})")
        elif names == "release":
            if h[2] != release:
                problems.append(f"{name}: its header doesn't name the release ({release})")
            # Today's firmware takes a part naming its own build ID only (ferrite_core::part::check_header).
            for mdl, bid, _ in users:
                if bid != release:
                    problems.append(f"{name}: names the release {release}, which the {MODELS[mdl]['name']}'s build "
                                    f"{bid} doesn't take")
    return problems


Plan = __import__("collections").namedtuple("Plan", "model build layout kind mcu_file mcu parts language")
Plan.__doc__ = """What one radio gets from a checked file: its build, layout and kind, its MCU image's name and bytes,
and its SPI parts [(name, addr, bytes)] in the manifest's order (the chosen language pack last)."""


def models(m):
    """The radios a checked file is for (model slugs, in the manifest's order)."""
    return ["rt950"] if m["format"] == FORMAT else [e["model"] for e in m["models"]]


def plan(m, entries, model="rt950", language=None, flash_size=None):
    """UPD-34: the entries for the connected radio's model from a checked file (format 1: the RT-950 Pro alone).
    Refused when the file has none for it, its SPI flash is smaller than the entry needs, or a language is asked
    that the entry doesn't offer. Every target is checked again here (UPD-24)."""
    if model not in MODELS:
        raise Refused([f"model {model!r}: not a radio this installer knows"])
    who = MODELS[model]["name"]
    if m["format"] == FORMAT:
        if model != "rt950":
            raise Refused([f"this file is for the RT-950 Pro only ({FORMAT}): nothing in it for the {who}"])
        e = {"model": "rt950", "build": m["build"], "layout": m.get("layout", LAYOUT), "kind": m.get("kind"),
             "mcu": "firmware.btf", "min_flash": None, "groups": [],
             "parts": [{"part": f["file"][4:], "file": f["file"], "addr": f["addr"], "max": f["max"]}
                       for f in m["files"] if f["target"] == "spi"]}
    else:
        e = next((x for x in m["models"] if x["model"] == model), None)
        if e is None:
            raise Refused([f"nothing in this file for the {who} (it has: "
                           f"{', '.join(MODELS[x['model']]['name'] for x in m['models'])})"])
    if flash_size is not None and e["min_flash"] is not None and flash_size < e["min_flash"]:
        raise Refused([f"the {who}'s SPI flash is {flash_size >> 10} KB; this update needs {e['min_flash'] >> 10} KB"])
    refs = [("spi/" + r["part"], r) for r in e["parts"]]
    if language is not None:
        opts = [o for g in e.get("groups") or [] if g["group"] == "language" for o in g["options"]]
        o = next((o for o in opts if o["option"] == language), None)
        if o is None:
            raise Refused([f"no language pack {language!r} for the {who} in this file (it has: "
                           f"{', '.join(x['option'] for x in opts) or 'none'})"])
        refs.append((f"spi/lang-{language}", o))
    parts = []
    for name, r in refs:
        b = entries[r["file"]]
        why = spi_target_problem(name, r["addr"], len(b), r["max"], e["layout"])
        if why:
            raise Refused([why])
        parts.append((name, r["addr"], b))
    return Plan(model, e["build"], e["layout"], e["kind"], e["mcu"], entries[e["mcu"]], parts, language)


def spi_parts(m, entries, model="rt950", language=None):
    """The SPI parts to write for `model`, in the manifest's order: (name, addr, bytes). Each target checked again."""
    return plan(m, entries, model, language).parts


def pick(parts, names):
    """Only the parts named (`flash.py --part airlines.bin`, the file names without `spi/`), in the file's order;
    all of them when none is named. Refused when a name isn't in the file."""
    if not names:
        return parts
    have = {n[4:] if n.startswith("spi/") else n for n, _, _ in parts}
    missing = [n for n in names if n not in have]
    if missing:
        raise Refused([f"no part {n} in this file (it has {', '.join(sorted(have))})" for n in missing])
    return [p for p in parts if (p[0][4:] if p[0].startswith("spi/") else p[0]) in names]


# ---- format 2: packing every radio into one file (UPD-32) ---------------------------------------------------------
def make_manifest2(radios, version, release):
    """A format 2 manifest and its files' contents for `radios`: dicts with model, build, kind, layout (default 3),
    min_flash (default the layout's), mcu (bytes), parts [(part, bytes, addr, most)] and languages [(code, name, bytes,
    addr, most)]. Each content is stored once (by SHA-256): one used by several radios is shared, its header must
    then name the release; a content one radio uses names that radio's build; the airline table names nothing."""
    seen = {}      # sha256 -> {"bytes", "users": set(models), "label"}
    order = []
    for r in radios:
        items = [(p, b) for p, b, _, _ in r.get("parts", [])] + [(f"lang-{c}.bin", b) for c, _, b, _, _ in
                                                                  r.get("languages", [])]
        for label, b in items:
            k = sha256(b)
            if k not in seen:
                seen[k] = {"bytes": b, "users": set(), "label": label}
                order.append(k)
            seen[k]["users"].add(r["model"])
    labels = {}
    for k in order:
        labels.setdefault(seen[k]["label"], []).append(k)
    path = {}
    for k in order:
        s = seen[k]
        if len(labels[s["label"]]) == 1:
            path[k] = f"spi/{s['label']}"
        else:   # the same part name with different bytes per radio: each radio's own
            path[k] = f"spi/{'-'.join(sorted(s['users']))}/{s['label']}"
    files, contents, models_out = [], {}, []
    for r in radios:
        mcu = f"firmware/{r['model']}{MODELS[r['model']]['mcu']}"
        files.append({"file": mcu, "size": len(r["mcu"]), "sha256": sha256(r["mcu"])})
        contents[mcu] = r["mcu"]
        layout = r.get("layout", LAYOUT)
        e = {"model": r["model"], "build": r["build"], "kind": r["kind"], "layout": layout,
             "min_flash": r.get("min_flash", LAYOUTS.get(layout, {}).get("min_flash", 4 << 20)), "mcu": mcu,
             "parts": [{"part": p, "file": path[sha256(b)], "addr": a, "max": most} for p, b, a, most in r.get("parts", [])]}
        if r.get("ui"):
            e["ui"] = r["ui"]   # UPD-37: a flavoured build's entry names its flavour; none: the standard flavour
        langs = r.get("languages") or []
        if langs:
            e["groups"] = [{"group": "language", "choose": "one",
                            "options": [{"option": c, "name": n, "file": path[sha256(b)], "addr": a, "max": most}
                                        for c, n, b, a, most in langs]}]
        models_out.append(e)
    for k in order:
        s = seen[k]
        names = "nothing" if airline_rows(s["bytes"]) is not None else "release" if len(s["users"]) > 1 else "build"
        files.append({"file": path[k], "size": len(s["bytes"]), "sha256": k, "names": names})
        contents[path[k]] = s["bytes"]
    return {"format": FORMAT2, "version": version, "release": release, "models": models_out, "files": files}, contents


def read_parts_dir(d):
    """A parts directory (ferrite-mkparts: parts.json and the parts) as [(part, bytes, addr, most)]."""
    with open(os.path.join(d, "parts.json")) as f:
        listed = json.load(f)
    out = []
    for p in listed:
        with open(os.path.join(d, p["file"]), "rb") as f:
            out.append((p["file"], f.read(), p["addr"], p["max"]))
    return out


def read_languages_dir(d):
    """A language packs directory: languages.json ([{"option": "de", "name": "Deutsch", "file": "de.bin"}]) and the
    packs, each for the whole LANGUAGES region: [(code, name, bytes, addr, most)]."""
    with open(os.path.join(d, "languages.json")) as f:
        listed = json.load(f)
    out = []
    for p in listed:
        with open(os.path.join(d, p["file"]), "rb") as f:
            out.append((p["option"], p["name"], f.read(), LANGUAGES[0], LANGUAGES[1] - LANGUAGES[0]))
    return out


def combine(path, radios, version, release):
    """Writes a format 2 file for `radios` (as make_manifest2's) and checks it as an installer would (unsigned)."""
    m, contents = make_manifest2(radios, version, release)
    write(path, m, contents)
    check(open(path, "rb"), dev_unsigned=True)
    return m


def sizes(m):
    """(the files' bytes in all, {model: the bytes its install uses}, the bytes several radios share): UPD-32's
    point, in numbers."""
    size = {f["file"]: f["size"] for f in m["files"]}
    if m["format"] == FORMAT:
        return sum(size.values()), {"rt950": sum(size.values())}, 0
    per, users = {}, {}
    for e in m["models"]:
        mine = {e["mcu"]} | {r["file"] for r in e.get("parts", [])}
        mine |= {o["file"] for g in e.get("groups") or [] for o in g["options"]}
        per[e["model"]] = sum(size[f] for f in mine)
        for f in mine:
            users.setdefault(f, set()).add(e["model"])
    shared = sum(size[f] for f, u in users.items() if len(u) > 1)
    return sum(size.values()), per, shared


# ---- writing the parts over the link (LINK-59 - LINK-62) ---------------------------------------------------------
DATA_READ, DATA_WRITE = 0x61, 0x62
OK, BAD_FRAME, BUSY = 0, 1, 7
PROGRAM_MAX = 64
def hello_layouts(hello):
    """LINK-62: (the layout the firmware stores, the one the chip's data is in), from HELLO's answer: after the
    version text, the build and the capability byte (protocol 1, decision 385)."""
    if len(hello) < 4:
        return (0, 0)
    t = hello[4 + hello[3]:]
    return (t[2], t[3]) if len(t) >= 4 else (0, 0)


LAYOUT_MOVING = 255  # layout.rs: the chip's data half moved (LINK-62)
MARK_MAGIC = 0x564D5246  # the migration mark's records (layout.rs MIGRATE_MARK), as Console's markFrom reads them


def mark_from(ask):
    """The layout the migration mark says a move began from, else None: 16-byte records in MIGRATE_MARK (magic, the
    layout from, ..., CRC-32 of the first 12 bytes), read raw (DATA_READ 0) up to the first erased one."""
    import zlib
    lo, hi = MIGRATE_MARK
    for at in range(lo, hi, 224):
        st, b = ask(DATA_READ, struct.pack("<BIB", 0, at, min(224, hi - at)))
        if st != OK:
            return None
        for o in range(0, len(b) - 15, 16):
            rec = b[o:o + 16]
            if rec == b"\xff" * 16:
                return None
            magic, frm = struct.unpack_from("<IH", rec)
            if magic == MARK_MAGIC and struct.unpack_from("<I", rec, 12)[0] == zlib.crc32(rec[:12]):
                return frm
    return None


def write_parts(ask, hello, parts, say=print, busy_s=15.0, clock=None, layout=LAYOUT):
    """Writes the SPI parts to a running Ferrite over the cable (UPD-21): each part's sectors erased and
    programmed (one whose CRC is right already is left alone), the part's CRC read back; then the layout stamp (LINK-62), on which the radio restarts (the RM-08 switches
    off: a reset drops its power hold). `ask(type, payload)` returns (status, payload); `hello` is HELLO's answer;
    `layout` the radio's entry's ([`plan`]). Every target is checked again first (UPD-24)."""
    import time as _t
    import zlib
    clock = clock or _t
    for name, addr, b in parts:
        why = spi_target_problem(name, addr, len(b), len(b), layout)
        if why:
            raise Refused([why])
    this, found = hello_layouts(hello)
    # UPD-16 (as Console's update, LINK-62): 255 ("half moved") with a migration mark that began from this very layout
    # means nothing was moved, only an earlier update's parts were cut before their stamp: writing them finishes it.
    if this == layout and found == LAYOUT_MOVING and mark_from(ask) == layout:
        say("the radio says 255, but its mark began from this layout: only the SPI parts were cut; writing them")
        found = layout
    if this != layout or found != layout:
        raise Refused([f"the radio's firmware stores layout {this} and its data is in layout {found}: finish the update "
                       "with Ferrite Console (it moves the data), then write the parts again (flash.py --parts-only)"])

    def go(ty, payload):
        end = clock.time() + busy_s
        while True:
            st, rest = ask(ty, payload)
            if st == OK:
                return rest
            # a frame damaged on the way (seen at Low Power Mode's 24 MHz) did nothing: sent again, not given up on,
            # which left the radio without its data until the parts were written again
            if st not in (BUSY, BAD_FRAME) or clock.time() > end:
                raise Refused([f"the radio answered {st} to 0x{ty:02X}: nothing more written; run --parts-only again"])
            clock.sleep(0.02)

    for k, (name, addr, b) in enumerate(parts, 1):
        ask(DATA_WRITE, struct.pack("<BBB", 3, k, len(parts)))  # UPD-16.2: "Part 2 of 4" on the radio; any answer
        wrote = 0
        for sec in range(addr, addr + len(b), SECTOR):
            part = b[sec - addr:sec - addr + SECTOR]
            # the whole sector as writing it would leave it (erased past the part's end): right already, left alone
            whole = zlib.crc32(part.ljust(SECTOR, b"\xff"))
            if struct.unpack("<I", go(DATA_READ, struct.pack("<BII", 1, sec, SECTOR)))[0] == whole:
                continue
            wrote += 1
            go(DATA_WRITE, struct.pack("<BI", 0, sec))
            for off in range(0, len(part), PROGRAM_MAX):
                chunk = part[off:off + PROGRAM_MAX]
                if chunk.count(0xFF) != len(chunk):               # erased bytes need no program
                    go(DATA_WRITE, struct.pack("<BI", 1, sec + off) + chunk)
        got = struct.unpack("<I", go(DATA_READ, struct.pack("<BII", 1, addr, len(b))))[0]
        if got != zlib.crc32(b):
            raise Refused([f"{name}: read back with CRC {got:08X}, written {zlib.crc32(b):08X}"])
        say(f"{name}: {len(b)} bytes at 0x{addr:06X}, read back ({wrote} of {-(-len(b) // SECTOR)} sectors written)")
    go(DATA_WRITE, struct.pack("<BH", 2, layout))
    say("stamped: the radio restarts with its parts")


def build_id(image):
    """The build ID (SELF-5) a firmware image carries: the commit, with "+" when built from changes."""
    import subprocess
    sha = os.environ.get("FERRITE_COMMIT") or subprocess.run(["git", "rev-parse", "--short=7", "HEAD"], capture_output=True, text=True, cwd=ROOT).stdout.strip()
    for cand in (sha + "+", sha):
        if cand and cand.encode() in image:
            return cand
    return None


def add_sig(path, minisig):
    _, _, entries = read(open(path, "rb"))
    m = json.loads(entries["manifest.json"])
    mbytes = entries["manifest.json"]
    tmp = path + ".tmp"
    with zipfile.ZipFile(tmp, "w", zipfile.ZIP_STORED) as z:
        z.writestr(zipfile.ZipInfo("manifest.json", (2026, 1, 1, 0, 0, 0)), mbytes)
        z.writestr(zipfile.ZipInfo("manifest.minisig", (2026, 1, 1, 0, 0, 0)), minisig)
        for f in m["files"]:
            z.writestr(zipfile.ZipInfo(f["file"], (2026, 1, 1, 0, 0, 0)), entries[f["file"]])
    os.replace(tmp, path)


def describe(m, signed, model=None):
    """One line a radio: its version, build, kind and layout, its MCU image and its parts (format 2: `model` alone,
    or every radio in the file)."""
    if m["format"] == FORMAT:
        parts = ", ".join(f"{f['file'][4:]} {f['size']} B at 0x{f['addr']:06X}" for f in m["files"] if f["target"] == "spi")
        fw = next(f for f in m["files"] if f["target"] == "mcu")
        return (f"Ferrite {m['version']} build {m['build']} ({m['kind']}, layout {m['layout']}), "
                f"{'signed' if signed else 'UNSIGNED'}: firmware.btf {fw['size']} B; {parts or 'no SPI parts'}")
    size = {f["file"]: f for f in m["files"]}
    users = {}
    for e in m["models"]:
        for r in e["parts"]:
            users.setdefault(r["file"], set()).add(e["model"])
    lines = [f"Ferrite {m['version']} release {m['release']} ({FORMAT2}), {'signed' if signed else 'UNSIGNED'}:"]
    for e in m["models"]:
        if model and e["model"] != model:
            continue
        parts = ", ".join(f"{r['part']} {size[r['file']]['size']} B at 0x{r['addr']:06X}"
                          f"{' (shared)' if len(users[r['file']]) > 1 else ''}" for r in e["parts"])
        langs = [o["option"] for g in e.get("groups") or [] for o in g["options"]]
        flav = f", flavour {e['ui']}" if e.get("ui") else ""
        lines.append(f"  {MODELS[e['model']]['name']}{flav}: build {e['build']} ({e['kind']}, layout {e['layout']}, "
                     f"{e['min_flash'] >> 20} MB flash at least): {e['mcu']} {size[e['mcu']]['size']} B; "
                     f"{parts or 'no SPI parts'}" + (f"; language packs (choose one): {', '.join(langs)}" if langs else ""))
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("pack")
    p.add_argument("out")
    p.add_argument("--btf", required=True)
    p.add_argument("--parts", help="a directory with parts.json and the parts (ferrite-mkparts)")
    p.add_argument("--kind", required=True)
    p.add_argument("--build", required=True)
    p.add_argument("--version", required=True)
    k = sub.add_parser("combine", help="every radio's image and parts in one file (format 2, UPD-32)")
    k.add_argument("out")
    k.add_argument("--model", nargs=4, action="append", required=True, metavar=("MODEL", "IMAGE", "PARTS_DIR", "KIND"),
                   help=f"a radio ({', '.join(MODELS)}), its packed image (.btf / .binX), its parts directory, its kind")
    k.add_argument("--release", required=True, help="the release's build ID (every radio's build, today)")
    k.add_argument("--version", required=True)
    k.add_argument("--languages", help="a directory of language packs (languages.json), for every radio")
    k.add_argument("--ui", help="UPD-37: the flavour these builds are (a lower-case slug: xl); none: the standard one")
    c = sub.add_parser("check")
    c.add_argument("file")
    c.add_argument("--dev-unsigned", action="store_true", help="accept an unsigned file (a local build)")
    c.add_argument("--model", help="also show what this radio gets (rt950, rm08)")
    c.add_argument("--language", help="with --model: the language pack chosen")
    sub.add_parser("sizes").add_argument("file")
    sub.add_parser("manifest").add_argument("file")
    s = sub.add_parser("add-sig")
    s.add_argument("file")
    s.add_argument("minisig")
    b = sub.add_parser("build-id")
    b.add_argument("image")
    a = ap.parse_args()
    if a.cmd == "pack":
        m = pack(a.out, a.btf, a.parts, a.kind, a.build, a.version)
        print(f"{a.out}: {describe(m, False)}")
    elif a.cmd == "combine":
        langs = read_languages_dir(a.languages) if a.languages else []
        radios = []
        for model, image, parts, kind in a.model:
            if model not in MODELS:
                sys.exit(f"unknown model {model}: {', '.join(MODELS)}")
            with open(image, "rb") as f:
                radios.append({"model": model, "build": a.release, "kind": kind, "mcu": f.read(),
                               "parts": read_parts_dir(parts), "languages": langs, "ui": a.ui})
        try:
            m = combine(a.out, radios, a.version, a.release)
        except Refused as e:
            sys.exit("the combined file doesn't check:\n  " + "\n  ".join(e.problems))
        print(f"{a.out}:\n{describe(m, False)}")
        total, per, shared = sizes(m)
        print(f"  {os.path.getsize(a.out)} B file; contents {total} B: " +
              ", ".join(f"{MODELS[k]['name']} {v} B" for k, v in per.items()) + f"; shared {shared} B")
    elif a.cmd == "check":
        try:
            m, entries, signed = check(open(a.file, "rb"), a.dev_unsigned)
            print(describe(m, signed))
            if a.model:
                p = plan(m, entries, a.model, a.language)
                print(f"for the {MODELS[a.model]['name']}: {p.mcu_file} {len(p.mcu)} B, then " +
                      (", ".join(f"{n[4:]} at 0x{ad:06X}" for n, ad, _ in p.parts) or "no parts"))
        except Refused as e:
            sys.exit("refused:\n  " + "\n  ".join(e.problems))
    elif a.cmd == "sizes":
        m = json.loads(read(open(a.file, "rb"))[0])
        total, per, shared = sizes(m)
        print(f"{a.file}: {os.path.getsize(a.file)} B; contents {total} B; " +
              ", ".join(f"{MODELS[k]['name']} {v} B" for k, v in per.items()) + f"; shared {shared} B")
    elif a.cmd == "manifest":
        sys.stdout.buffer.write(read(open(a.file, "rb"))[0])
    elif a.cmd == "add-sig":
        add_sig(a.file, open(a.minisig, "rb").read())
    elif a.cmd == "build-id":
        bid = build_id(open(a.image, "rb").read())
        if not bid:
            sys.exit(f"{a.image}: no build ID for this commit in the image (built from another commit? rebuild)")
        print(bid)


if __name__ == "__main__":
    main()
