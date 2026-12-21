"""Hiram flavour's boot logo part (UPD-23, UPD-37): Hiram Percy Maxim portrait medallion.

Ships in Hiram's update file as its `logo.bin` SPI part (32 KB slot at 0x240000, zero MCU flash):

    python3 tools/hiramlogo.py render SOURCE.jpg [PREVIEW.png]   (uses ImageMagick `magick`; writes committed body)
    python3 tools/hiramlogo.py part BUILD OUT                    (stdlib only; packs `logo.bin` for `mkbtf.sh hiram`)

Body format is identical to `tools/xllogo.py` and `crates/ferrite-ui/src/logo.rs`:
  ring_len: u16 LE, wind_len: u16 LE, ring_rle, wind_rle (each 112x112 4-bit RLE).
  - Mask 0 (`RING`, drawn in `TEXT`): 16-level grayscale portrait of Hiram Percy Maxim with soft circular vignette.
  - Mask 1 (`WIND`, drawn in `BLUE`): crisp 2 px circular accent medallion ring framing the portrait.
"""
import math
import os
import struct
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
BODY = os.path.join(HERE, "hiramlogo", "logo-hiram.body")
SIZE = 112
MAGIC, FORMAT, HEADER = b"FLGO", 1, 32
SLOT = 0x8000  # ferrite_core::part::LOGO: 32 KB at 0x240000

# 4x4 Bayer matrix (0..15) for clean, artifact-free 4-bit ordered dithering on ST7789
BAYER4 = [
    [0, 8, 2, 10],
    [12, 4, 14, 6],
    [3, 11, 1, 9],
    [15, 7, 13, 5],
]


def render_masks(src_path):
    """Crop, contrast-enhance, vignette, and 4-bit dither the portrait into (ring[112*112], wind[112*112])."""
    # Crop tightly around Hiram Percy Maxim's head, collar, and upper shoulders (for 1397x1536 portrait:
    # square 900x900 starting at +235+165 centers his face nicely inside the 112px medallion).
    # Use ImageMagick to crop, auto-level/sigmoidal contrast for crisp 4-bit facial detail, and output raw 8-bit gray.
    cmd = [
        "magick",
        src_path,
        "-colorspace", "Gray",
        "-crop", "940x940+215+135",
        "+repage",
        "-resize", f"{SIZE}x{SIZE}!",
        "-sigmoidal-contrast", "5,45%",
        "-level", "4%,96%,1.08",
        "-unsharp", "0x0.8+0.7+0.02",
        "gray:-",
    ]
    raw = subprocess.check_output(cmd)
    assert len(raw) == SIZE * SIZE, f"expected {SIZE*SIZE} gray bytes, got {len(raw)}"

    cx = (SIZE - 1) / 2.0
    cy = (SIZE - 1) / 2.0
    r_inner = 48.0   # portrait stays full strength inside r=48
    r_fade = 52.5    # smoothly fades to 0 before the medallion ring
    r_ring_in = 51.8
    r_ring_out = 54.4

    ring = [0] * (SIZE * SIZE)
    wind = [0] * (SIZE * SIZE)

    for y in range(SIZE):
        for x in range(SIZE):
            dx = x - cx
            dy = y - cy
            r = math.hypot(dx, dy)

            # Mask 0: Portrait inside circular vignette
            if r < r_fade:
                g = raw[y * SIZE + x] / 255.0
                # Soft edge fade into background between r_inner and r_fade
                if r > r_inner:
                    t = (r_fade - r) / (r_fade - r_inner)
                    vig = t * t * (3.0 - 2.0 * t)
                else:
                    vig = 1.0
                val = g * vig * 15.0
                # Subtle 4x4 ordered dither (+/- 0.35 step) to avoid harsh 4-bit facial banding
                dither = (BAYER4[y & 3][x & 3] / 15.0 - 0.5) * 0.7
                q = int(round(val + dither))
                ring[y * SIZE + x] = max(0, min(15, q))

            # Mask 1: Crisp anti-aliased circular medallion ring
            if r_ring_in - 1.0 <= r <= r_ring_out + 1.0:
                if r < r_ring_in:
                    a = max(0.0, 1.0 - (r_ring_in - r))
                elif r > r_ring_out:
                    a = max(0.0, 1.0 - (r - r_ring_out))
                else:
                    a = 1.0
                wind[y * SIZE + x] = max(0, min(15, int(round(a * 15.0))))
                # Clear portrait pixels behind the outer ring so ring stays pure accent color
                if a > 0.5:
                    ring[y * SIZE + x] = 0

    return ring, wind


def rle(a, w, h):
    """4-bit mask rows as runs (matches tools/mkassets.py and crates/ferrite-ui/src/font4.rs)."""
    def enc(zmin, fmin):
        out = bytearray()
        for y in range(h):
            row, i, lit = a[y * w:(y + 1) * w], 0, []

            def flush():
                while lit:
                    n = min(len(lit), 128)
                    chunk = lit[:n]
                    del lit[:n]
                    out.append(0x80 | (n - 1))
                    out.extend(chunk[j] << 4 | (chunk[j + 1] if j + 1 < n else 0) for j in range(0, n, 2))
            while i < w:
                v, j = row[i], i
                while j < w and row[j] == v:
                    j += 1
                if (v == 0 and j - i >= zmin) or (v == 15 and j - i >= fmin):
                    flush()
                    run = j - i
                    while run:
                        n = min(run, 64)
                        out.append((0x40 if v else 0) | (n - 1))
                        run -= n
                    i = j
                else:
                    lit.append(v)
                    i += 1
            flush()
        return bytes(out)
    return min((enc(z, f) for z in range(1, 6) for f in range(1, 8)), key=len)


def render(src_path, preview_path=None):
    ring, wind = render_masks(src_path)
    ring_rle = rle(ring, SIZE, SIZE)
    wind_rle = rle(wind, SIZE, SIZE)
    body = struct.pack("<HH", len(ring_rle), len(wind_rle)) + ring_rle + wind_rle
    assert len(body) + HEADER <= SLOT, f"logo body {len(body)} exceeds {SLOT - HEADER} B slot"

    if preview_path:
        write_preview(ring, wind, preview_path)
    return body


def write_preview(ring, wind, preview_path):
    """Write a 3-theme (Dark, Night Red, Daylight) 240x320 splash preview PNG via ImageMagick."""
    themes = [
        # (name, bg_rgb, text_rgb, blue_rgb, sub_rgb)
        ("dark", (0x0E, 0x11, 0x16), (0xF2, 0xF5, 0xFA), (0x4D, 0x9F, 0xFF), (0x8B, 0x94, 0x9E)),
        ("night", (0x08, 0x00, 0x00), (0xE8, 0x20, 0x20), (0xA8, 0x12, 0x12), (0x78, 0x10, 0x10)),
        ("day", (0xF4, 0xF6, 0xF9), (0x12, 0x16, 0x1D), (0x0A, 0x58, 0xCA), (0x52, 0x5B, 0x67)),
    ]
    W, H = 240, 320
    gap = 12
    total_w = W * 3 + gap * 2
    buf = bytearray([0x22] * (total_w * H * 3))

    def blend_rgb(bg, fg, a15):
        return tuple((bg[c] * (15 - a15) + fg[c] * a15 + 7) // 15 for c in range(3))

    for ti, (tname, bg, fg, acc, _sub) in enumerate(themes):
        ox = ti * (W + gap)
        for y in range(H):
            row_off = (y * total_w + ox) * 3
            for x in range(W):
                buf[row_off + x * 3:row_off + x * 3 + 3] = bytes(bg)
        lx = (W - SIZE) // 2
        ly = 24
        cx = (SIZE - 1) / 2.0
        cy = (SIZE - 1) / 2.0
        for py in range(SIZE):
            for px in range(SIZE):
                a1 = ring[py * SIZE + px]
                a2 = wind[py * SIZE + px]
                if tname == "day" and math.hypot(px - cx, py - cy) <= 53.0:
                    c = (0x12, 0x16, 0x1D)
                    if a1:
                        c = blend_rgb(c, (0xF2, 0xF5, 0xFA), a1)
                else:
                    c = bg
                    if a1:
                        c = blend_rgb(c, fg, a1)
                if a2:
                    c = blend_rgb(c, acc, a2)
                idx = ((ly + py) * total_w + (ox + lx + px)) * 3
                buf[idx:idx + 3] = bytes(c)

    subprocess.run(
        ["magick", "-size", f"{total_w}x{H}", "-depth", "8", "rgb:-", preview_path],
        input=bytes(buf),
        check=True,
    )


def part(build, body):
    """The part file: ferrite_core::part's 32-byte header for `build` (at most 16 bytes), then the body."""
    b = build.encode()
    assert len(b) <= 16, "a build ID is 16 bytes at most"
    h = MAGIC + struct.pack("<HH", FORMAT, 0) + b.ljust(16, b"\0") + struct.pack("<II", len(body), zlib.crc32(body))
    out = h + body
    assert len(out) <= SLOT, f"logo.bin: {len(out)} bytes, the slot holds {SLOT}"
    return out


def main(argv):
    if argv[:1] == ["render"] and len(argv) in (2, 3):
        preview = argv[2] if len(argv) == 3 else None
        body = render(argv[1], preview)
        os.makedirs(os.path.dirname(BODY), exist_ok=True)
        with open(BODY, "wb") as f:
            f.write(body)
        print(f"{os.path.relpath(BODY)}: {len(body)} bytes (slot {SLOT - HEADER} B)")
    elif argv[:1] == ["part"] and len(argv) == 3:
        with open(BODY, "rb") as f:
            body = f.read()
        with open(argv[2], "wb") as f:
            f.write(part(argv[1], body))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
