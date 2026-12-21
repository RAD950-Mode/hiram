#!/usr/bin/env python3
"""A video of the radio from a storyboard: the simulator plays each block's script (the firmware's own screens,
recorded frame by frame), each block gets a 1920 x 1080 card with its captions left and right and the screen in
the middle at 3x, and the blocks are joined with fades.

    python3 tools/promo/mkvideo.py [STORY] [-o OUT.mp4] [--only N]   (from ferrite/; default tools/promo/preview.story)

Needs ffmpeg and Google Chrome (headless, to draw the cards). The storyboard format is described at the top of
preview.story. Work files go to target/promo/; --only N records just block N (to tune a script quickly).
"""
import argparse
import html
import os
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]  # ferrite/
WORK = ROOT / "target" / "promo"
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
FPS = 50  # the harness steps 20 ms a frame
# 2x: an even scale keeps every pixel's colour inside the video's 2 x 2 chroma blocks, so edges stay crisp (3x
# smeared them), and leaves room around the screen.
SCALE = 2
SW, SH = 240 * SCALE, 320 * SCALE
PAD = 36  # the bezel around the screen
FADE = 0.4
# Each radio block ends on its last frame for this long before the fade, so the viewer can read it (`hold:` per block).
HOLD = 1.5
# Where the screen goes, by the block's layout: captions on both sides (center), all on the right, or all on the left.
SCREEN_AT = {"center": ((1920 - SW) // 2, 190), "right": (330, 190), "left": (1920 - 330 - SW, 190)}
# The frame: 1920 x 1080, or 1080 x 1920 for a story with `format: short` (a YouTube Short, set_format).
VW, VH = 1920, 1080
# The clips' pixel format: 4:2:0 for landscape (sent out as is), 4:4:4 for a Short (scaled up at the end).
PIXFMT = "yuv420p"
SHORT = False
CHIP_K = 1.0  # the key chips' size
# A Short's card: the captions centred above the screen, bigger type for a phone (added to card.html's style).
SHORT_CSS = """
html, body { width: 1080px; height: 1920px; }
.col { text-align: center; align-items: center; gap: 22px; }
h1 { font-size: 84px; }
p { font-size: 42px; line-height: 1.3; color: #c3cad3; }
.n { font-size: 20px; bottom: auto; top: 44px; }
.center { padding: 0 70px; gap: 40px; }
.center h1 { font-size: 112px; line-height: 1.05; }
.center p { max-width: 920px; font-size: 48px; }
.logo { width: 220px; height: 220px; }
"""


def set_format(short):
    """`format: short`: a vertical 1080 x 1920 video, the screen at 4x (even: crisp edges) near the top, the
    captions above it and the keys under it. Landscape stories keep the module's defaults untouched."""
    global VW, VH, SHORT, SCALE, SW, SH, SCREEN_AT, CHIP_K, PIXFMT
    if not short:
        return
    VW, VH, SHORT, SCALE, CHIP_K, PIXFMT = 1080, 1920, True, 4, 1.5, "yuv444p"
    SW, SH = SCR[0] * SCALE, SCR[1] * SCALE
    at = ((VW - SW) // 2, 420)
    SCREEN_AT = {"center": at, "right": at, "left": at}

# The radio a story shows (`radio:` on any block): its screen (the simulator's frames), where the screen goes, and
# the simulator built for it. The RT-950 Pro is the default; the RM-08's landscape screen sits lower and further out,
# so its text columns keep their width.
SCR = (240, 320)
# An `images` block (`kind: images`, `images: a.png; b.png`, `seconds:` each): screenshots of another screen (Ferrite
# Touch's 1024 x 600) shown 1:1, never scaled, at the right, with the captions at the left and `footer:` under them.
IMG_W, IMG_H = 1024, 600
IMG_AT = (1920 - 110 - IMG_W, 230)
LABEL = "RT-950 PRO"
RADIOS = {
    "rt950": {"label": "RT-950 PRO", "screen": (240, 320), "at": None, "features": [], "target": "target"},
    "rm08": {"label": "RM-08", "screen": (320, 240), "at": {"center": (640, 250), "right": (250, 250), "left": (1030, 250)},
             "features": ["--features", "radio-rm08"], "target": "target/rm08"},
}


def use_radio(name):
    """Sets the screen size and places for the story's radio (the RT-950 Pro's are the module's defaults)."""
    global SCR, SW, SH, SCREEN_AT, LABEL
    r = RADIOS[name]
    LABEL = r["label"]
    SCR = r["screen"]
    SW, SH = SCR[0] * SCALE, SCR[1] * SCALE
    if r["at"]:
        SCREEN_AT = r["at"]
    return r


def parse(path):
    blocks = []
    for raw in path.read_text().split("\n---\n"):
        b, key = {}, None
        for line in raw.splitlines():
            if line.startswith("#") and key != "script":
                continue
            if key == "script" and (line.startswith("  ") or not line.strip()):
                b["script"] = b.get("script", "") + line.strip() + "\n"
                continue
            if ":" in line and not line.startswith(" "):
                key, val = line.split(":", 1)
                key = key.strip()
                b[key] = val.strip()
        if b:
            blocks.append(b)
    return blocks


def paras(text):
    return "".join(f"<p>{html.escape(t.strip())}</p>" for t in text.split("||") if t.strip())


def card(b, n, total, out):
    logo = (HERE / "logo.svg").read_text()
    kind = b.get("kind", "")
    if kind == "images":
        x, y = IMG_AT
        bezel = f'<div class="bezel" style="left:{x - PAD}px;top:{y - PAD}px;width:{IMG_W + 2 * PAD}px;height:{IMG_H + 2 * PAD}px"></div>'
        w = x - PAD - 80 - 120
        cols = f'<div class="col al" style="left:120px;width:{w}px"><h1>{html.escape(b.get("title", ""))}</h1>{paras(b.get("left", ""))}{paras(b.get("right", ""))}</div>'
        body = bezel + cols + f'<div class="n">{html.escape(b.get("footer", ""))}</div>'
    elif kind in ("intro", "outro"):
        body = f'<div class="center">{logo.replace("<svg", "<svg class=\"logo\"", 1)}<h1>{html.escape(b.get("title", ""))}</h1>{paras(b.get("left", ""))}</div>'
    else:
        lay = b.get("layout", "center")
        x, y = SCREEN_AT[lay]
        title = f'<h1>{html.escape(b.get("title", ""))}</h1>'
        bezel = f'<div class="bezel" style="left:{x - PAD}px;top:{y - PAD}px;width:{SW + 2 * PAD}px;height:{SH + 2 * PAD}px"></div>'
        if SHORT:
            # All the captions centred above the screen (a Short's top, under the phone's own buttons).
            cols = f'<div class="col" style="top:110px;bottom:{VH - (y - PAD - 30)}px;left:60px;width:{VW - 120}px">{title}{paras(b.get("left", ""))}{paras(b.get("right", ""))}</div>'
        elif lay == "center":
            cols = (f'<div class="col al" style="left:110px;width:{x - PAD - 190}px">{title}{paras(b.get("left", ""))}</div>'
                    f'<div class="col" style="left:{x + SW + PAD + 80}px;width:{1920 - x - SW - PAD - 190}px">{paras(b.get("right", ""))}</div>')
        elif lay == "right":
            l = x + SW + PAD + 120
            # A packet card (`packet:`) takes the column's bottom: the captions centre above it.
            low = f"bottom:{1080 - (y + SH - 240)}px;" if b.get("packet") else ""
            cols = f'<div class="col" style="{low}left:{l}px;width:{1920 - l - 160}px">{title}{paras(b.get("left", ""))}{paras(b.get("right", ""))}</div>'
        else:
            w = x - PAD - 120 - 160
            low = f"bottom:{1080 - (y + SH - 240)}px;" if b.get("packet") else ""
            cols = f'<div class="col al" style="{low}left:160px;width:{w}px">{title}{paras(b.get("left", ""))}{paras(b.get("right", ""))}</div>'
        body = bezel + cols + f'<div class="n">{LABEL} · SIMULATOR, THE FIRMWARE\'S OWN SCREENS</div>'
    page = (HERE / "card.html").read_text().replace("{{FONTS}}", "file://" + str(ROOT / "fonts")).replace("{{BODY}}", body)
    if SHORT:
        page = page.replace("</style>", SHORT_CSS + "</style>", 1)
    src = out.with_suffix(".html")
    src.write_text(page)
    # Its own throwaway profile (a running Chrome's can hang a headless one), and a timeout with retries.
    for attempt in range(3):
        try:
            subprocess.run([CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--no-first-run",
                            "--run-all-compositor-stages-before-draw",
                            f"--user-data-dir={WORK / 'chrome'}", f"--window-size={VW},{VH}",
                            f"--screenshot={out}", f"file://{src}"], check=True, capture_output=True, timeout=60)
            # Chrome sometimes takes the shot before the page's bottom rows are drawn (white there, Dec 20, 2026):
            # every card is dark at its corners, so a white corner means draw it again.
            from PIL import Image
            if Image.open(out).convert("RGB").getpixel((4, 1075)) != (255, 255, 255):
                return
            print(f"  card {out.name}: drawn part white, trying again ({attempt + 1})")
            continue
        except subprocess.TimeoutExpired:
            print(f"  card {out.name}: Chrome timed out, trying again ({attempt + 1})")
    sys.exit(f"Chrome couldn't draw {out.name}")


# Keys shown under the screen as they're pressed (Alex, Oct 21, 2026: it makes the videos tutorials) (a block's `keys: off` hides them): the harness's key names as on
# the radio's keycaps.
KEY_NAMES = {"OK": "MENU", "MENU": "MENU", "BACK": "BACK", "UP": "\u25b2", "DOWN": "\u25bc", "LEFT": "\u25c0",
             "RIGHT": "\u25b6", "SLOT": "SLOT", "VM": "V/M", "STAR": "*", "HASH": "#", "SIDE1": "SIDE1",
             "SIDE2": "SIDE2", "PTT": "PTT", "PTTB": "PTT B"}
GROUP_S = 0.8   # presses closer than this share one chip
LINGER_S = 1.2  # a chip stays this long after its last press


def key_events(path):
    """[(start_s, end_s, [(text, is_key)])] from a recording's NN.keys: presses close together share a chip;
    keys held together (down ... up) are one chip ("hold SIDE1 + SIDE2") from the first down to the last up."""
    if not path.exists():
        return []
    chips, cur, held, held_from = [], None, [], None

    def flush():
        nonlocal cur
        if cur:
            chips.append((cur[0], cur[1] + LINGER_S, cur[2]))
            cur = None

    def add(t, tokens):
        nonlocal cur
        if cur and t - cur[1] <= GROUP_S:
            cur[1] = t
            cur[2] += [(" ", False)] + tokens
        else:
            flush()
            cur = [t, t, tokens]

    for line in path.read_text().splitlines():
        f, step = line.split("\t", 1)
        t = int(f) / FPS
        cmd, _, arg = step.partition(" ")
        arg = arg.strip()
        name = KEY_NAMES.get(arg, arg)
        if cmd == "press":
            add(t, [(name, True)])
        elif cmd == "hold":
            add(t, [("hold", False), (" ", False), (name, True)])
        elif cmd == "type":
            add(t, [x for c in arg for x in ((c, True), (" ", False))][:-1])
        elif cmd == "menu":
            add(t, [("MENU", True)] + [x for c in arg.split() for x in ((" ", False), (c, True))])
        elif cmd == "knob":
            n = int(arg)
            add(t, [("knob", False), (" ", False), ((f"+{n}" if n > 0 else f"\u2212{-n}"), True)])
        elif cmd == "down":
            flush()
            if not held:
                held_from = t
            held.append(name)
        elif cmd == "up" and name in held:
            held.remove(name)
            if not held:
                toks, names = [("hold", False), (" ", False)], held_names
                for k, nm in enumerate(names):
                    toks += ([(" + ", False)] if k else []) + [(nm, True)]
                chips.append((held_from, t + LINGER_S, toks))
        if cmd == "down":
            held_names = list(held)
    flush()
    chips.sort()
    # One chip at a time: each ends where the next begins.
    return [(a, min(b, chips[k + 1][0]) if k + 1 < len(chips) else b, x) for k, (a, b, x) in enumerate(chips)]


def chip_png(tokens, out):
    """A row of keycaps (dark text on light caps) and words, on a dark rounded bar."""
    from PIL import Image, ImageDraw, ImageFont
    k = CHIP_K
    f = ImageFont.truetype(str(ROOT / "fonts" / "JetBrainsMono-Bold.ttf"), round(30 * k))
    pad, cap_pad, h = round(18 * k), round(10 * k), round(64 * k)
    draw0 = ImageDraw.Draw(Image.new("RGBA", (10, 10)))
    widths = [draw0.textlength(t, font=f) + (2 * cap_pad if k else 0) for t, k in tokens]
    w = int(sum(widths) + 2 * pad)
    im = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((0, 0, w - 1, h - 1), round(14 * k), fill=(22, 26, 32, 235), outline=(70, 78, 90, 255), width=2)
    x = pad
    for (t, k), wd in zip(tokens, widths):
        if k:
            d.rounded_rectangle((x, round(12 * k), x + wd, h - round(12 * k)), round(7 * k), fill=(236, 233, 225, 255))
            d.text((x + cap_pad, h / 2), t, font=f, fill=(20, 22, 26, 255), anchor="lm")
        else:
            d.text((x, h / 2), t, font=f, fill=(201, 205, 211, 255), anchor="lm")
        x += wd
    im.save(out)
    return w, h


def packet_png(b, out, width):
    """A packet card (`packet:`): what the radio sends, which it doesn't show, as a map or a receiving radio shows it:
    the sender, "position" and the comment (`packet_comment:`, as a parser reads it) with the `packet_mark:` part
    in C's violet; under it, small and dim, the raw TNC2 line. Copied from the firmware's own output, never typed."""
    from PIL import Image, ImageDraw, ImageFont
    pkt, mark, text = b["packet"], b.get("packet_mark", ""), b.get("packet_comment", "")
    font = lambda w, n: ImageFont.truetype(str(ROOT / "fonts" / f"JetBrainsMono-{w}.ttf"), n)
    label, big, bold, raw = font("Bold", 20), font("Regular", 34), font("Bold", 34), font("Regular", 15)
    pad = 28
    while raw.size > 11 and raw.getlength("raw: " + pkt) > width - 2 * pad:
        raw = font("Regular", raw.size - 1)
    h = pad + 30 + 2 * 50 + 34 + pad - 10
    im = Image.new("RGBA", (width, h), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((0, 0, width - 1, h - 1), 16, fill=(11, 13, 16, 245), outline=(45, 52, 62, 255), width=2)
    d.text((pad, pad - 4), b.get("packet_note", "SENT ON AIR"), font=label, fill=(110, 118, 128, 255))
    y = pad + 34
    call = pkt.split(">", 1)[0]
    d.text((pad, y), call, font=bold, fill=(236, 238, 240, 255))
    d.text((pad + bold.getlength(call), y), " \u00b7 position", font=big, fill=(150, 158, 168, 255))
    y += 50
    m0 = text.find(mark) if mark else -1
    parts = [(text, None)] if m0 < 0 else [(text[:m0], None), (mark, 1), (text[m0 + len(mark):], None)]
    x = pad
    for t, on in parts:
        d.text((x, y), t, font=big, fill=(167, 139, 250, 255) if on else (230, 232, 235, 255))
        x += big.getlength(t)
    y += 58
    d.text((pad, y), "raw: " + pkt, font=raw, fill=(85, 92, 102, 255))
    im.save(out)
    return width, h


def paced(script, gap):
    """A script with `gap` ms between key presses (`key_gap:`), so each keycap and the screen it leads to can be
    seen: `menu 0 5 6` and `type 123` become their presses, and a wait goes between two presses in a row. Under
    0.8 s apart the presses still share one keycap chip."""
    steps = []
    for line in script.splitlines():
        cmd, _, arg = line.strip().partition(" ")
        if cmd == "menu":
            steps += [("home", False), ("press OK", True)] + [(f"press {d}", True) for d in arg.split()]
        elif cmd == "type":
            steps += [(f"press {c}", True) for c in arg.strip()]
        elif line.strip():
            steps.append((line.strip(), cmd in ("press", "hold", "knob")))
    out = []
    for k, (st, key) in enumerate(steps):
        out.append(st)
        if key and k + 1 < len(steps) and steps[k + 1][1]:
            out.append(f"wait {gap}ms")
    return "\n".join(out) + "\n"


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *args], check=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("story", nargs="?", default=str(HERE / "preview.story"))
    ap.add_argument("-o", "--out", default=str(WORK / "preview.mp4"))
    ap.add_argument("--only", type=int, help="record and render only this block (0-based)")
    a = ap.parse_args()
    if not shutil.which("ffmpeg") or not os.path.exists(CHROME):
        sys.exit("needs ffmpeg and Google Chrome")
    blocks = parse(Path(a.story))
    radio = use_radio(next((b["radio"] for b in blocks if b.get("radio")), "rt950"))
    # `format: short` (any block): a vertical YouTube Short.
    set_format(any(b.get("format") == "short" for b in blocks))
    WORK.mkdir(parents=True, exist_ok=True)
    shows = [i for i, b in enumerate(blocks) if b.get("kind") not in ("intro", "outro", "images")]
    picked = [a.only] if a.only is not None else list(range(len(blocks)))

    # `key_gap:` (ms; any block sets the story's, a block can set its own): a pause between key presses.
    story_gap = next((b["key_gap"] for b in blocks if b.get("key_gap")), "")

    # The recorder: one radio, every picked radio block's setup and script in turn.
    rec = [i for i in picked if i in shows]
    if rec:
        subprocess.run(["cargo", "build", "-q", "--release", "-p", "ferrite-sim", "--bin", "ferrite-sim-record", *radio["features"],
                        "--target-dir", str(ROOT / radio["target"])], cwd=ROOT, check=True)
        args = [str(WORK / "frames")]
        for i in rec:
            for part in ("setup", "script"):
                f = WORK / f"{i:02}.{part}"
                text = blocks[i].get(part, "").replace(";", "\n")
                gap = blocks[i].get("key_gap", story_gap)
                f.write_text(paced(text, int(gap)) if part == "script" and gap else text)
                args.append(str(f))
        subprocess.run([str(ROOT / radio["target"] / "release" / "ferrite-sim-record"), *args], cwd=ROOT, check=True)

    clips = []
    for i in picked:
        b = blocks[i]
        png = WORK / f"card{i:02}.png"
        n = shows.index(i) + 1 if i in shows else 0
        card(b, n, len(shows), png)
        clip = WORK / f"clip{i:02}.mp4"
        if i in shows:
            raw = WORK / "frames" / f"{rec.index(i):02}.rgb"
            x, y = SCREEN_AT[b.get("layout", "center")]
            hold = float(b.get("hold", HOLD))
            secs = raw.stat().st_size / (SCR[0] * SCR[1] * 3) / FPS + hold
            # The keys pressed, as chips under the screen (`keys: off` hides them).
            chips = [] if b.get("keys", "on") == "off" else key_events(WORK / "frames" / f"{rec.index(i):02}.keys")
            inputs, chain = [], f"[1]tpad=stop_mode=clone:stop_duration={hold},scale={SW}:{SH}:flags=neighbor[s];[0][s]overlay={x}:{y}:shortest=1[v0]"
            for c, (t0, t1, toks) in enumerate(chips):
                cp = WORK / f"chip{i:02}_{c:02}.png"
                cw, _ = chip_png(toks, cp)
                inputs += ["-loop", "1", "-framerate", str(FPS), "-i", str(cp)]
                cx = x + SW // 2 - cw // 2
                chain += f";[v{c}][{c + 2}]overlay={cx}:{y + SH + PAD + 26}:shortest=1:enable='between(t,{t0:.2f},{t1:.2f})'[v{c + 1}]"
            # A packet card (`packet:`) in the captions' column from `packet_at:` seconds on.
            last = f"v{len(chips)}"
            if b.get("packet"):
                pp = WORK / f"packet{i:02}.png"
                col = x + SW + PAD + 120 if b.get("layout") == "right" else 160
                pw, ph = packet_png(b, pp, 1920 - col - 100 if b.get("layout") == "right" else x - PAD - 280)
                inputs += ["-loop", "1", "-framerate", str(FPS), "-i", str(pp)]
                chain += f";[{last}][{len(chips) + 2}]overlay={col}:{y + SH - ph}:shortest=1:enable='gte(t,{float(b.get('packet_at', 0)):.2f})'[vp]"
                last = "vp"
            chain += f";[{last}]fade=t=in:st=0:d={FADE},fade=t=out:st={secs - FADE:.2f}:d={FADE},format={PIXFMT}"
            ffmpeg("-loop", "1", "-framerate", str(FPS), "-i", str(png),
                   "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{SCR[0]}x{SCR[1]}", "-framerate", str(FPS), "-i", str(raw),
                   *inputs, "-filter_complex", chain,
                   "-r", str(FPS), "-c:v", "libx264", "-crf", "12", "-tune", "animation", "-preset", "slow", str(clip))
        elif b.get("kind") == "images":
            per = float(b.get("seconds", "3"))
            imgs = [str(Path(a.story).resolve().parent / f.strip()) for f in b["images"].split(";") if f.strip()]
            secs = per * len(imgs)
            ins, chain, last = [], "", "0"
            for k, f in enumerate(imgs):
                ins += ["-loop", "1", "-framerate", str(FPS), "-i", f]
                chain += f"[{last}][{k + 1}]overlay={IMG_AT[0]}:{IMG_AT[1]}:enable='between(t,{k * per:.2f},{(k + 1) * per:.2f})'[i{k}];"
                last = f"i{k}"
            chain += f"[{last}]fade=t=in:st=0:d={FADE},fade=t=out:st={secs - FADE:.2f}:d={FADE},format=yuv420p"
            ffmpeg("-loop", "1", "-framerate", str(FPS), "-i", str(png), *ins, "-t", f"{secs:.2f}", "-filter_complex", chain,
                   "-r", str(FPS), "-c:v", "libx264", "-crf", "12", "-tune", "animation", "-preset", "slow", str(clip))
        else:
            secs = float(b.get("seconds", "3"))
            ffmpeg("-loop", "1", "-framerate", str(FPS), "-i", str(png), "-t", str(secs),
                   "-vf", f"fade=t=in:st=0:d={FADE},fade=t=out:st={secs - FADE:.2f}:d={FADE},format={PIXFMT}",
                   "-r", str(FPS), "-c:v", "libx264", "-crf", "12", "-tune", "animation", "-preset", "slow", str(clip))
        clips.append(clip)
        print(f"block {i}: {b.get('title', '')} ({secs:.1f} s)")

    lst = WORK / "clips.txt"
    lst.write_text("".join(f"file '{c}'\n" for c in clips))
    out = Path(a.out) if a.only is None else WORK / f"block{a.only:02}.mp4"
    silent = WORK / "silent.mp4"
    ffmpeg("-f", "concat", "-safe", "0", "-i", str(lst), "-c", "copy", str(silent))
    if SHORT:
        # A Short is drawn at 1080 x 1920 in 4:4:4 (no colour bleed on the screen's pixels), then doubled to
        # 2160 x 3840 pixel for pixel and sent out as 4:2:0: the colour keeps full 1080 resolution, and YouTube gives
        # a 4K upload a far higher bit rate than a 1080p one, so the radio's pixels stay crisp after its re-encode.
        big = WORK / "silent-4k.mp4"
        ffmpeg("-i", str(silent), "-vf", "scale=iw*2:ih*2:flags=neighbor,format=yuv420p", "-c:v", "libx264", "-crf", "14",
               "-tune", "animation", "-preset", "slow", str(big))
        silent = big
    # Music: a `music:` file from the storyboard (relative to it), licensed for this use; none: a silent video.
    length = float(subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(silent)],
                                  capture_output=True, text=True, check=True).stdout)
    music = next((b["music"] for b in blocks if b.get("music")), "")
    if not music:
        shutil.copy(silent, out)
        print(f"wrote {out} (no music)")
        return
    if not Path(music).is_absolute():
        music = str(Path(a.story).resolve().parent / music)
    ffmpeg("-i", str(silent), "-stream_loop", "-1", "-i", music, "-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k",
           "-af", f"afade=t=in:d=0.5,afade=t=out:st={length - 2:.2f}:d=2", "-t", f"{length:.2f}", "-movflags", "+faststart", str(out))
    print(f"wrote {out}")


if __name__ == "__main__":
    main()
