"""Hiram flavour's boot logo part (UPD-23, UPD-37): Hiram Percy Maxim portrait medallion +
Comp D 'Official Flavour of Ferrite' candy-cup sublogo & mini Ferrite toroid.

Ships in Hiram's update file as its `logo.bin` SPI part (32 KB slot at 0x240000, zero MCU flash):

    python3 tools/hiramlogo.py render SOURCE.jpg [PREVIEW.png]   (uses ImageMagick `magick`; writes committed body)
    python3 tools/hiramlogo.py sublogo CUP.jpg                   (appends HFLV sprite chunk to committed body)
    python3 tools/hiramlogo.py part BUILD OUT                    (stdlib only; packs `logo.bin` for `mkbtf.sh hiram`)

Body format is backwards-compatible with `tools/xllogo.py` and `crates/ferrite-ui/src/logo.rs`:
  ring_len: u16 LE, wind_len: u16 LE, ring_rle, wind_rle (each 112x112 4-bit RLE),
  followed optionally by an `HFLV` extension chunk:
    magic: b"HFLV" (4 B)
    cup_w: u8, cup_h: u8, pal_n: u8 (<= 63), tor_s: u8 (18)
    palette: [u16 LE; pal_n]  (RGB565 for indices 1..=pal_n; index 0 = transparent)
    cup_pix: [u8; cup_w * cup_h]
    tor_pix: [u8; tor_s * tor_s]  (low nibble = ring alpha 0..15, high nibble = wind alpha 0..15)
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
    r_inner = 46.0   # portrait stays full strength inside r=46
    r_fade = 55.0    # smoothly vignettes into the background with no border ring

    ring = [0] * (SIZE * SIZE)
    wind = [0] * (SIZE * SIZE)

    for y in range(SIZE):
        for x in range(SIZE):
            dx = x - cx
            dy = y - cy
            r = math.hypot(dx, dy)

            # Mask 0: Portrait inside soft circular vignette (no border ring)
            if r < r_fade:
                g = raw[y * SIZE + x] / 255.0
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


def decode_rle(data, w, h):
    out = []
    i = 0
    n = len(data)
    while i < n and len(out) < w * h:
        b = data[i]
        i += 1
        if b & 0x80:
            cnt = (b & 0x7F) + 1
            nbytes = (cnt + 1) // 2
            for k in range(cnt):
                byte = data[i + k // 2]
                out.append((byte >> 4) if (k % 2 == 0) else (byte & 0xF))
            i += nbytes
        else:
            v = 15 if (b & 0x40) else 0
            out.extend([v] * ((b & 0x3F) + 1))
    return out[: w * h]


def pack_sublogo(cup_src, cup_w=72, cup_h=46, pal_n=63, tor_s=18):
    """Build Comp D `logo-hiram.body`: 92px portrait centered at (55.5, 51.5) in 112x112 RING +
    empty WIND + HFLV chunk (muted Take 6 candy-cup sprite with solid dark contour + 18x18 Ferrite toroid).
    """
    import collections

    # 1. Rescale existing 112x112 portrait in BODY cleanly to 92px diameter centered at (55.5, 51.5)
    old = open(BODY, "rb").read()
    old_lr, _ = struct.unpack("<HH", old[:4])
    src_ring = decode_rle(old[4 : 4 + old_lr], SIZE, SIZE)

    def sample(fx, fy):
        x0, y0 = int(math.floor(fx)), int(math.floor(fy))
        dx, dy = fx - x0, fy - y0
        def g(x, y):
            return src_ring[y * SIZE + x] if 0 <= x < SIZE and 0 <= y < SIZE else 0.0
        return (g(x0, y0) * (1 - dx) * (1 - dy) + g(x0 + 1, y0) * dx * (1 - dy) +
                g(x0, y0 + 1) * (1 - dx) * dy + g(x0 + 1, y0 + 1) * dx * dy)

    cx, cy_src, cy_dst = (SIZE - 1) / 2.0, (SIZE - 1) / 2.0, 51.5
    scale = 92.0 / 110.0
    r_inner, r_fade = 38.5, 45.5
    new_ring = [0] * (SIZE * SIZE)
    for y in range(SIZE):
        for x in range(SIZE):
            dx, dy = x - cx, y - cy_dst
            r = math.hypot(dx, dy)
            if r < r_fade:
                v = sample(cx + dx / scale, cy_src + dy / scale)
                if r > r_inner:
                    t = (r_fade - r) / (r_fade - r_inner)
                    v *= t * t * (3.0 - 2.0 * t)
                dither = (BAYER4[y & 3][x & 3] / 15.0 - 0.5) * 0.5
                new_ring[y * SIZE + x] = max(0, min(15, int(round(v + dither))))
    ring_rle = rle(new_ring, SIZE, SIZE)
    wind_rle = rle([0] * (SIZE * SIZE), SIZE, SIZE)

    # 2. Extract muted Take 6 cup with crisp opaque dark contour around white 'flavour' script
    dims = subprocess.check_output(["magick", "identify", "-format", "%w %h", cup_src]).decode().split()
    iw, ih = int(dims[0]), int(dims[1])
    raw = subprocess.check_output(["magick", cup_src, "-modulate", "94,55,98", "-depth", "8", "rgb:-"])
    br, bg_c, bb = raw[0], raw[1], raw[2]

    visited = bytearray(iw * ih)
    q = collections.deque()
    for x in range(iw):
        q.append((x, 0)); q.append((x, ih - 1))
    for y in range(ih):
        q.append((0, y)); q.append((iw - 1, y))
    while q:
        x, y = q.popleft()
        pos = y * iw + x
        if visited[pos]:
            continue
        r, g, b = raw[pos * 3], raw[pos * 3 + 1], raw[pos * 3 + 2]
        if abs(r - br) + abs(g - bg_c) + abs(b - bb) > 22:
            continue
        visited[pos] = 1
        if x > 0: q.append((x - 1, y))
        if x + 1 < iw: q.append((x + 1, y))
        if y > 0: q.append((x, y - 1))
        if y + 1 < ih: q.append((x, y + 1))

    # Build foreground mask, dilate by 9px at source (~1.3px at 72px) with dark charcoal #151A22 so 'flavour' pops on Daylight!
    fg = bytearray(iw * ih)
    minx, miny, maxx, maxy = iw, ih, 0, 0
    for y in range(ih):
        for x in range(iw):
            pos = y * iw + x
            if not visited[pos]:
                fg[pos] = 1
                if x < minx: minx = x
                if x > maxx: maxx = x
                if y < miny: miny = y
                if y > maxy: maxy = y

    pad = 14
    minx = max(0, minx - pad); miny = max(0, miny - pad)
    maxx = min(iw - 1, maxx + pad); maxy = min(ih - 1, maxy + pad)
    cw, ch = maxx - minx + 1, maxy - miny + 1

    # Horizontal & vertical separable dilation (radius 10px at ~750px source => ~1.0px dark halo at 72px)
    rad = max(2, int(round(cw / cup_w * 1.15)))
    h_dil = bytearray(cw * ch)
    for y in range(ch):
        sy = miny + y
        run = 0
        # prefix sum for fast 1D dilation
        ps = [0] * (cw + 1)
        for x in range(cw):
            ps[x + 1] = ps[x] + fg[sy * iw + minx + x]
        for x in range(cw):
            if ps[min(cw, x + rad + 1)] - ps[max(0, x - rad)] > 0:
                h_dil[y * cw + x] = 1
    dil = bytearray(cw * ch)
    for x in range(cw):
        ps = [0] * (ch + 1)
        for y in range(ch):
            ps[y + 1] = ps[y] + h_dil[y * cw + x]
        for y in range(ch):
            if ps[min(ch, y + rad + 1)] - ps[max(0, y - rad)] > 0:
                dil[y * cw + x] = 1

    rgba = bytearray(cw * ch * 4)
    for y in range(ch):
        sy = miny + y
        for x in range(cw):
            pos = sy * iw + minx + x
            dst = (y * cw + x) * 4
            if fg[pos]:
                rgba[dst : dst + 4] = bytes((raw[pos * 3], raw[pos * 3 + 1], raw[pos * 3 + 2], 255))
            elif dil[y * cw + x]:
                rgba[dst : dst + 4] = bytes((0x16, 0x1B, 0x24, 255))
            else:
                rgba[dst : dst + 4] = b"\x00\x00\x00\x00"

    # Resize to exact cup_w x cup_h box (centered, preserving aspect) via ImageMagick
    small_rgba = subprocess.check_output([
        "magick", "-size", f"{cw}x{ch}", "-depth", "8", "rgba:-",
        "-resize", f"{cup_w}x{cup_h}",
        "-background", "none", "-gravity", "Center", "-extent", f"{cup_w}x{cup_h}",
        "-depth", "8", "rgba:-",
    ], input=bytes(rgba))
    assert len(small_rgba) == cup_w * cup_h * 4

    # Quantize opaque pixels to pal_n RGB565 colors using ImageMagick (-colors pal_n on opaque-only strip)
    opaque_rgb = bytearray()
    opaque_mask = bytearray(cup_w * cup_h)
    for i in range(cup_w * cup_h):
        a = small_rgba[i * 4 + 3]
        if a >= 128:
            opaque_mask[i] = 1
            opaque_rgb.extend(small_rgba[i * 4 : i * 4 + 3])
        else:
            opaque_rgb.extend(b"\x00\x00\x00")

    # Quantize RGB of the cup with ImageMagick (dither none for clean flat-vector look)
    q_rgb = subprocess.check_output([
        "magick", "-size", f"{cup_w}x{cup_h}", "-depth", "8", "rgb:-",
        "+dither", "-colors", str(pal_n), "-depth", "8", "rgb:-",
    ], input=bytes(opaque_rgb))

    def to565(r, g, b):
        return ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)

    pal = []
    pal_map = {}
    cup_pix = bytearray(cup_w * cup_h)
    for i in range(cup_w * cup_h):
        if not opaque_mask[i]:
            cup_pix[i] = 0
            continue
        c565 = to565(q_rgb[i * 3], q_rgb[i * 3 + 1], q_rgb[i * 3 + 2])
        idx = pal_map.get(c565)
        if idx is None:
            if len(pal) < pal_n:
                pal.append(c565)
                idx = len(pal)
                pal_map[c565] = idx
            else:
                # nearest RGB565 fallback
                r0, g0, b0 = (c565 >> 11) << 3, ((c565 >> 5) & 63) << 2, (c565 & 31) << 3
                best_j, best_d = 1, 10**9
                for j, p565 in enumerate(pal, 1):
                    pr, pg, pb = (p565 >> 11) << 3, ((p565 >> 5) & 63) << 2, (p565 & 31) << 3
                    d = (pr - r0) ** 2 + (pg - g0) ** 2 + (pb - b0) ** 2
                    if d < best_d:
                        best_d, best_j = d, j
                idx = best_j
        cup_pix[i] = idx

    # 3. Render 18x18 4x4-supersampled Ferrite toroid (low nibble = ring 0..15, high nibble = wind 0..15)
    cx_t = cy_t = (tor_s - 1) / 2.0
    k = tor_s / 120.0
    offs = (-0.375, -0.125, 0.125, 0.375)
    segs = []
    for wi in range(12):
        a = math.radians(-225.0 + wi * 270.0 / 11.0)
        segs.append((cx_t + 20 * k * math.cos(a), cy_t + 20 * k * math.sin(a),
                     cx_t + 53 * k * math.cos(a), cy_t + 53 * k * math.sin(a)))
    hw = max(0.55, 4.8 * k / 2.0)
    tor_pix = bytearray(tor_s * tor_s)
    for y in range(tor_s):
        for x in range(tor_s):
            rh = wh = 0
            for oy in offs:
                py = y + oy
                for ox in offs:
                    px = x + ox
                    d = math.hypot(px - cx_t, py - cy_t)
                    if 21 * k <= d <= 39 * k:
                        rh += 1
                    for x0, y0, x1, y1 in segs:
                        vx, vy = x1 - x0, y1 - y0
                        t = max(0.0, min(1.0, ((px - x0) * vx + (py - y0) * vy) / (vx * vx + vy * vy)))
                        if math.hypot(px - (x0 + t * vx), py - (y0 + t * vy)) <= hw:
                            wh += 1
                            break
            ra = (rh * 15 + 8) // 16
            wa = (wh * 15 + 8) // 16
            tor_pix[y * tor_s + x] = (wa << 4) | ra

    # Assemble HFLV extension chunk
    hflv = bytearray(b"HFLV")
    hflv.extend(struct.pack("<BBBB", cup_w, cup_h, len(pal), tor_s))
    for p565 in pal:
        hflv.extend(struct.pack("<H", p565))
    hflv.extend(cup_pix)
    hflv.extend(tor_pix)

    body = struct.pack("<HH", len(ring_rle), len(wind_rle)) + ring_rle + wind_rle + bytes(hflv)
    assert len(body) + HEADER <= SLOT, f"logo body {len(body)} exceeds {SLOT - HEADER} B slot"
    return body, len(ring_rle), len(wind_rle), len(pal), len(hflv)


def main(argv):
    if argv[:1] == ["render"] and len(argv) in (2, 3):
        preview = argv[2] if len(argv) == 3 else None
        body = render(argv[1], preview)
        os.makedirs(os.path.dirname(BODY), exist_ok=True)
        with open(BODY, "wb") as f:
            f.write(body)
        print(f"{os.path.relpath(BODY)}: {len(body)} bytes (slot {SLOT - HEADER} B)")
    elif argv[:1] == ["sublogo"] and len(argv) == 2:
        body, lr, lw, npal, lhflv = pack_sublogo(argv[1])
        with open(BODY, "wb") as f:
            f.write(body)
        print(f"{os.path.relpath(BODY)}: {len(body)} B total (ring={lr} B, wind={lw} B, HFLV={lhflv} B, pal={npal} colors; slot {SLOT - HEADER} B)")
    elif argv[:1] == ["part"] and len(argv) == 3:
        with open(BODY, "rb") as f:
            body = f.read()
        with open(argv[2], "wb") as f:
            f.write(part(argv[1], body))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
