"""A photograph of the panel against the simulator's picture of the same screen (tools/camera.py; numpy only).

Three steps, each kept apart so it can be tested on its own:

- Geometry: where the panel is in the camera's picture, as a projective map from panel pixels to photo pixels, found by
  fitting the simulator's picture to the photo of the same screen (`fit_quad`). The camera and the radio don't move in
  a run, so it is fitted once on a busy screen and only nudged by part of a pixel for each photo (`nudge`).
- Look: how the camera sees the panel's colours, one fit over several screens of a run (`Look.fit`): the panel's light
  through the lens' blur, mixed between the channels, uneven over the panel, and bent by the camera's curve. After it
  the simulator's picture can be drawn as the camera would see it.
- Compare: the photo minus that drawing, less what the camera's noise and a little misregistration explain; what is
  left in clumps is a difference (`compare`). A clump inside a masked box doesn't count and is reported as masked.

Panel pictures are (H, W, 3) floats, 0-255; boxes are (x0, y0, x1, y1), the far edges not included.
"""
import numpy as np

W, H = 240, 320


def panel(w, h):
    """The panel's size, before anything else here is used (the RM-08's lies on its side: 320 x 240)."""
    global W, H
    W, H = w, h


def rgb565(raw):
    """RGB565 little-endian bytes as an (H, W, 3) float picture."""
    v = np.frombuffer(raw, dtype="<u2").reshape(H, W).astype(np.int32)
    return np.stack([(v >> 11 & 31) * 255 / 31, (v >> 5 & 63) * 255 / 63, (v & 31) * 255 / 31], axis=-1)


# ---- Geometry ----

def homography(src, dst):
    """The projective map (3 x 3) taking the four points `src` to `dst`."""
    a, b = [], []
    for (x, y), (u, v) in zip(src, dst):
        a += [[x, y, 1, 0, 0, 0, -u * x, -u * y], [0, 0, 0, x, y, 1, -v * x, -v * y]]
        b += [u, v]
    return np.append(np.linalg.solve(np.array(a, float), np.array(b, float)), 1).reshape(3, 3)


def quad_map(quad):
    """Panel pixels to photo pixels, from the photo's corners of the panel (top left, top right, bottom right, bottom
    left)."""
    return homography([(0, 0), (W, 0), (W, H), (0, H)], quad)


def sample(img, x, y):
    """`img` (h, w[, c]) at float positions, bilinear; outside, the edge."""
    h, w = img.shape[:2]
    x, y = np.clip(x, 0, w - 1.001), np.clip(y, 0, h - 1.001)
    xi, yi = x.astype(int), y.astype(int)
    fx, fy = x - xi, y - yi
    if img.ndim == 3:
        fx, fy = fx[..., None], fy[..., None]
    return (img[yi, xi] * (1 - fx) * (1 - fy) + img[yi, xi + 1] * fx * (1 - fy)
            + img[yi + 1, xi] * (1 - fx) * fy + img[yi + 1, xi + 1] * fx * fy)


def at_quad(photo, quad, x, y):
    """The photo at panel positions x, y."""
    m = quad_map(quad)
    d = m[2, 0] * x + m[2, 1] * y + m[2, 2]
    u = (m[0, 0] * x + m[0, 1] * y + m[0, 2]) / d
    v = (m[1, 0] * x + m[1, 1] * y + m[1, 2]) / d
    return sample(photo, u - 0.5, v - 0.5)


# What the camera sees of the panel with its backlight off (camera.py's reflected()): the camera's own lamps and the room
# mirrored in the glass. Taken off every photograph; it shows no picture, so no fault of one can hide in it.
LIGHT = None


def light(picture):
    global LIGHT
    LIGHT = None if picture is None else np.asarray(picture, np.float32)


def warp(photo, quad, dx=0.0, dy=0.0, over=3):
    """The photo's panel as a W x H picture: each panel pixel the mean of over x over samples inside it."""
    s = (np.arange(over) + 0.5) / over
    out = 0
    for oy in s:
        for ox in s:
            x, y = np.meshgrid(np.arange(W) + ox + dx, np.arange(H) + oy + dy)
            out = out + at_quad(photo, quad, x, y)
    out = out / over ** 2
    if LIGHT is not None:  # (less where the picture is bright: the camera's scale is pressed together there)
        glass = LIGHT if out.ndim == 3 else grey(LIGHT)
        out = np.maximum(out - glass * (1 - out / 255), 0)
    return out


def blur(img, s):
    """A Gaussian blur of `s` pixels (the edge repeated)."""
    if s <= 0:
        return img
    r = max(1, int(3 * s + 0.5))
    k = np.exp(-0.5 * (np.arange(-r, r + 1) / s) ** 2)
    k /= k.sum()
    for axis in (0, 1):
        pad = [(0, 0)] * img.ndim
        pad[axis] = (r, r)
        p = np.pad(img, pad, mode="edge")
        out = 0
        for i, w in enumerate(k):
            sl = [slice(None)] * img.ndim
            sl[axis] = slice(i, i + img.shape[axis])
            out = out + w * p[tuple(sl)]
        img = out
    return img


def grey(img):
    return img @ np.array([0.3, 0.6, 0.1])


def box(img, r):
    """The mean over (2 r + 1) x (2 r + 1) pixels (the edge repeated): a wide blur, cheaply."""
    for ax in (0, 1):
        pad = [(0, 0)] * img.ndim
        pad[ax] = (r + 1, r)
        c = np.cumsum(np.pad(img, pad, mode="edge"), axis=ax)
        n = c.shape[ax]
        img = (np.take(c, range(2 * r + 1, n), ax) - np.take(c, range(0, n - 2 * r - 1), ax)) / (2 * r + 1)
    return img


def _norm(a):
    a = a - box(a, 12)
    return a / (np.sqrt(box(a * a, 12)) + 4)


def _agree(a, b):
    return float((a * b).sum() / np.sqrt((a * a).sum() * (b * b).sum() + 1e-9))


def score(photo, quad, want):
    """How well the photo's panel at `quad` matches `want` (both grey, blurred alike, `want` maybe at every second
    pixel), -1 to 1: local contrast only, so the exposure and the backlight's unevenness don't matter."""
    step = H // want.shape[0]
    x, y = np.meshgrid(np.arange(0, W, step) + 0.5, np.arange(0, H, step) + 0.5)
    return _agree(_norm(at_quad(photo, quad, x, y)), want)


def fit_quad(photo, quad, want, log=None):
    """The panel's corners in the photo near the guess `quad` (within about 25 photo pixels), with their score:
    each corner coordinate walked to the best score, on blurred pictures first, then sharper ones."""
    photo, want = grey(photo), grey(want) ** 0.6
    q = np.array(quad, float)
    for s, step in ((6, 12), (4, 6), (2.5, 3), (1.5, 1.5), (0.8, 0.7), (0.5, 0.3), (0.5, 0.12)):
        px = np.hypot(q[1][0] - q[0][0], q[1][1] - q[0][1]) / W  # photo pixels to a panel pixel
        sharp, step2 = photo, 2 if s > 1 else 1
        photo_s = blur(sharp, s * px)
        want_s = _norm(blur(want, s)[::step2, ::step2] if step2 == 1 else (blur(want, s)[::2, ::2] + blur(want, s)[1::2, 1::2]) / 2)
        best = score(photo_s, q, want_s)
        for _ in range(12):
            was = best
            moves = [np.full((4, 2), 1.0) * d for d in ((1, 0), (0, 1))]  # the whole panel
            moves += [np.array([[a, 0], [b, 0], [b, 0], [a, 0]], float) for a, b in ((1, 0), (0, 1))]  # the sides
            moves += [np.array([[0, a], [0, a], [0, b], [0, b]], float) for a, b in ((1, 0), (0, 1))]
            for i in range(4):  # each corner
                for d in ((1, 0), (0, 1)):
                    m = np.zeros((4, 2))
                    m[i] = d
                    moves.append(m)
            for m in moves:
                for sign in (step, -step):
                    while True:
                        c = score(photo_s, q + m * sign, want_s)
                        if c <= best + 1e-6:
                            break
                        q, best = q + m * sign, c
            if best - was < 1e-4:
                break
        if log:
            log(f"  blur {s}: {best:.4f}")
    return q.tolist(), best


def nudge(photo, quad, want, most=1.0):
    """(dx, dy) in panel pixels that line the photo up best with `want`, at most `most` each way."""
    p, w = grey(photo), grey(want) ** 0.6
    b = _norm(blur(w, 0.6))
    best, at, step = -2, (0.0, 0.0), 0.5
    while step > 0.05:
        x0, y0 = at
        for dx in (x0 - step, x0, x0 + step):
            for dy in (y0 - step, y0, y0 + step):
                if abs(dx) > most or abs(dy) > most:
                    continue
                a = _norm(warp(p, quad, dx, dy, over=1))
                c = _agree(a, b)
                if c > best:
                    best, at = c, (dx, dy)
        step /= 2
    return at


# ---- The camera's look ----

def _place():
    y, x = np.mgrid[0:H, 0:W]
    return x / W * 2 - 1, y / H * 2 - 1


def _spots():
    """The places' terms: a slope and a bend over the panel, up and down most (the panel's viewing angle)."""
    x, y = _place()
    return [np.ones((H, W)), x, y, y * y, x * y, x * x]


def _spread():
    x, y = _place()[:2]
    return np.stack([np.ones_like(x), x, y, x * y, x * x, y * y], -1)


def _part(m, by=6):
    """The part of a mask that has anything in it, `by` px more on each side, and where that is."""
    r, c = np.flatnonzero(m.any(1)), np.flatnonzero(m.any(0))
    if not len(r):
        return m[:0, :0], np.s_[:0, :0]
    at = np.s_[max(0, r[0] - by):r[-1] + 1 + by, max(0, c[0] - by):c[-1] + 1 + by]
    return m[at], at


def _colours(want):
    return (want @ np.array([65536.0, 256.0, 1.0])).astype(int)


class Look:
    """The simulator's picture as the camera sees the panel. The panel's colours change with the angle the camera
    looks from (yellow goes grey and dark greys go black towards the top), so each camera channel is a sum of the
    light's channels, their brightest and their mean, each at three powers, every one with a slope and a bend over the
    panel (_spots): a ridge fit on photographs, a pixel that doesn't fit (a real difference) counting for less. A
    second fit on the drawing's own slopes and bends takes up what is left at the edges: the lens, the camera's
    sharpening."""

    def __init__(self, blur_px=0.45, coef=None, edge=None, tint=None, noise=3.0):
        self.blur_px, self.noise = blur_px, noise
        self.tint = {int(k): np.array(v) for k, v in (tint or {}).items()}
        self.coef = None if coef is None else np.array(coef)
        self.edge = None if edge is None else np.array(edge)

    def _terms(self, want):
        light = np.clip(blur((want / 255) ** 2.2, self.blur_px), 0, 1)
        lum = light @ np.array([0.25, 0.6, 0.15])
        t = [np.ones((H, W)), box(box(light.mean(-1), 12), 12)]
        for v in (light[..., 0], light[..., 1], light[..., 2], lum, light.max(-1)):
            t += [v, v ** 0.5, v ** 0.25]
        return np.stack([(a * p).astype(np.float32) for a in t for p in _spots()], -1)

    @staticmethod
    def _edges(s):
        """The slopes and bends of a drawing (one channel), as terms."""
        r = [np.roll(s, d, ax) for ax in (1, 0) for d in (1, -1)]
        g = [(r[1] - r[0]) / 2, (r[3] - r[2]) / 2, r[0] + r[1] - 2 * s, r[2] + r[3] - 2 * s]
        return np.stack([a * p for a in g for p in _spots()], -1)

    @staticmethod
    def _ridge(t, y, keep, rounds, heavy=1.0):
        wt = np.ones(len(y)) * heavy
        for _ in range(rounds):
            tw = t * wt[:, None]
            k = np.linalg.solve(tw.T @ t + keep * wt.sum() * np.eye(t.shape[1]), tw.T @ y)
            r = y - t @ k
            wt = heavy / (1 + (r / (3 * (np.median(np.abs(r)) + DOUBT))) ** 2)
        return k, float((wt * r * r).sum() / wt.sum())

    def fit(self, pairs, blurs=(0.6, 0.8, 1.0), rounds=8, most=150000):
        """From (photo's panel, simulator's picture) pairs of the same screens. Returns self."""
        rng = np.random.default_rng(0)
        # What a colour looks like is told by the places filled with it (nothing else within 2 px), as many pixels of
        # each colour as of the dark background, and a colour few screens have counts for more (by the root of its share).
        n, picks, kinds = max(60, most // len(pairs) // 12), [], []
        for _, w in pairs:
            k = (w @ np.array([65536, 256, 1])).ravel()
            busy = box(np.abs(w - np.median(w, axis=(0, 1))).max(-1), 1).ravel() > 12
            same = np.ones((H, W), bool)
            for ax in (0, 1):
                for d in (-2, -1, 1, 2):
                    same &= np.all(np.roll(w, d, ax) == w, -1)
            full = np.nonzero(same.ravel())[0]
            got = []
            for c in np.unique(k[full]):
                at = full[k[full] == c]
                got.append(rng.choice(at, min(n if len(got) else 4 * n, len(at)), replace=False))
            full = np.concatenate(got)
            text = np.nonzero(busy & ~same.ravel())[0]
            text = rng.choice(text, min(4 * n, len(text)), replace=False)
            picks.append(np.concatenate([full, text]))
            kinds.append(np.concatenate([k[full], np.full(len(text), -1)]))
        _, at, many = np.unique(np.concatenate(kinds), return_inverse=True, return_counts=True)
        heavy = np.clip(np.sqrt(np.median(many) / many), 0.2, 3)[at]
        heavy[np.concatenate(kinds) < 0] = 1.0
        y = np.concatenate([p.reshape(-1, 3)[k] for (p, _), k in zip(pairs, picks)]).astype(float)
        best = None
        for b in blurs:
            self.blur_px = b
            t = np.concatenate([self._terms(w).reshape(W * H, -1)[k] for (_, w), k in zip(pairs, picks)]).astype(float)
            got = [self._ridge(t, y[:, c], 1e-5, rounds, heavy) for c in range(3)]
            left = sum(e for _, e in got)
            if best is None or left < best[0]:
                best = (left, b, np.array([k for k, _ in got]).T)
        _, self.blur_px, self.coef = best
        rows = [[], [], []]
        for p, w in pairs[:: max(1, len(pairs) // 60)]:
            s = self._terms(w) @ self.coef
            for c in range(3):
                e = self._edges(s[..., c])
                m = np.abs(e[..., ::6]).max(-1) > 3
                m[:2] = m[-2:] = m[:, :2] = m[:, -2:] = False
                rows[c].append((e[m], (p[..., c] - s[..., c])[m]))
        got = [self._ridge(np.concatenate([a for a, _ in r]), np.concatenate([b for _, b in r]), 1e-3, rounds) for r in rows]
        self.edge = np.array([k for k, _ in got]).T
        self._tints(pairs)
        self.left = float(np.sqrt(np.mean([np.mean((p - self.draw(w)) ** 2) for p, w in pairs[:: max(1, len(pairs) // 20)]])))
        return self

    def _tints(self, pairs, most=72):
        """What the formula gets wrong of the theme's own colours (a yellow dot, a purple badge: too few pixels to bend
        it): per colour an offset and how it changes over the panel, from all the screens that have it. One screen with that
        colour wrong stands out from the others; a colour wrong everywhere would be taken in: `bent()` names those."""
        self.tint, by, share = {}, {}, {}
        for _, w in pairs:
            for c, n in zip(*np.unique(_colours(w), return_counts=True)):
                if n >= 12:
                    share[int(c)] = share.get(int(c), 0) + min(int(n), 200) + (5000 if n > 600 else 0)  # (a fill anywhere first)
        top = sorted(share, key=lambda c: -share[c])[:most]
        at_ = _spread()
        for p, w in pairs:
            left, k = p - self.draw(w), _colours(w)
            for c in top:
                is_c, at = _part(k == c)
                if is_c.sum() < 12:
                    continue
                m = blur(is_c.astype(float), self.blur_px)
                some = np.argwhere(is_c & (m > 0.45))[:: max(1, int(is_c.sum()) // 200)]
                if len(some):
                    a, b = some[:, 0], some[:, 1]
                    by.setdefault(c, []).append((at_[at][a, b], left[at][a, b] / m[a, b][:, None]))
        for c, got in by.items():
            at, left = np.concatenate([a for a, _ in got]), np.concatenate([b for _, b in got])
            if len(at) >= 20:
                self.tint[c] = np.array([self._ridge(at, left[:, k], 0.02, 6)[0] for k in range(3)])

    def bent(self, over=40):
        """Colours the camera sees more than `over` levels from what the formula says, as #rrggbb."""
        return [f"#{c:06x}" for c, k in self.tint.items() if np.abs(k[:, 0]).max() > over]

    def straight(self):
        """Each of the camera's channels sees mostly its own colour of the panel: a panel with red and blue swapped
        would fit too, but not like this."""
        got = []
        for c in range(3):
            flat = np.zeros((H, W, 3))
            flat[..., c] = 160
            got.append(self.draw(flat)[H // 2, W // 2])
        return bool(got[0][0] > got[2][0] and got[2][2] > got[0][2])

    def draw(self, want):
        s = self._terms(want) @ self.coef
        s = np.stack([s[..., c] + self._edges(s[..., c]) @ self.edge[:, c] for c in range(3)], -1)
        if self.tint:
            k, at = _colours(want), _spread()
            for c, t in self.tint.items():
                is_c, box_ = _part(k == c)
                if is_c.size:
                    s[box_] += blur(is_c.astype(float), self.blur_px)[..., None] * (at[box_] @ t.T)
        return np.clip(s, 0, 255)

    def dump(self):
        return dict(blur_px=self.blur_px, coef=self.coef.tolist(), edge=self.edge.tolist(),
                    tint={k: v.tolist() for k, v in self.tint.items()}, noise=self.noise)


class Looks:
    """A Look for each theme (`theme` of the readback): the camera's glare and gamma differ between a white screen and a
    black one more than one fit can hold. A theme with fewer than FEW screens is drawn by the fit over all of them."""
    FEW = 4
    glint = None  # (the room's light on the panel's edge, from this run: _glint)

    def __init__(self, all_=None, themes=None, noise=3.0):
        self.all = Look(**all_) if isinstance(all_, dict) else all_
        self.themes = {k: Look(**v) if isinstance(v, dict) else v for k, v in (themes or {}).items()}
        self.noise = noise

    def fit(self, trios):
        """From (photo's panel, simulator's picture, theme) of each screen. Returns self."""
        self.all = Look().fit([(p, w) for p, w, _ in trios])
        by = {}
        for p, w, t in trios:
            by.setdefault(t, []).append((p, w))
        self.themes = {t: Look().fit(v) for t, v in by.items() if len(by) > 1 and len(v) >= self.FEW}
        self.left = self.all.left if not self.themes else max(x.left for x in self.themes.values())
        self.glint = self._glint(trios)
        return self

    def _glint(self, trios, few=20, side=14, most=30.0):
        """The room's light mirrored at the panel's sides and foot (the day moves it from run to run): what every
        screen's photograph has more than its drawing there, whatever it shows. Smooth, only light added, never at
        the top (the status bar is on every screen, and its faults must count) nor further in than `side` pixels."""
        if len(trios) < few:
            return None
        some = trios[:: max(1, len(trios) // 60)]
        d = np.median([p - self.draw(w, t) for p, w, t in some], axis=0)
        x, y = np.meshgrid(np.arange(W), np.arange(H))
        near = np.clip(side - np.minimum(np.minimum(x, W - 1 - x), H - 1 - y), 0, 4) / 4 * (y > 24)
        return (np.clip(blur(d, 2.5), 0, most) * near[..., None]).astype(np.float32)

    def draw(self, want, theme=None, panel=None):
        """The picture as the camera would see it; with the photo's `panel`, the room's light as strong as in it (the
        sun moves during a run: none to three times its middle)."""
        seen = self.themes.get(theme, self.all).draw(want)
        if self.glint is None or self.glint.max() < 2:
            return seen
        k = 1.0
        if panel is not None:
            at = self.glint.sum(-1) > 0.5 * self.glint.sum(-1).max()
            k = float(np.clip(np.median((panel - seen)[at].sum(-1) / self.glint[at].sum(-1)), 0, 3))
        return np.minimum(seen + k * self.glint, 255)

    def straight(self):
        return self.all.straight()

    def dump(self):
        return dict(all_=self.all.dump(), themes={k: v.dump() for k, v in self.themes.items()}, noise=self.noise)


# ---- The comparison ----

# What counts as a difference: a clump of at least CLUMP panel pixels whose smoothed excess is over LIMIT (camera
# levels, 0-255, after the allowance). tools/tests/test_camera.py holds what they must catch and what they must let pass.
# A pixel's word in the look's fit halves at 3 x (the median error + DOUBT) levels off.
DOUBT = 30
LIMIT, CLUMP, EDGE = 9.0, 10, 2


def clumps(mask):
    """The connected clumps of a boolean picture (8 neighbours): [(pixels, box)], the largest first."""
    lab = np.zeros(mask.shape, int)
    out = []
    ys, xs = np.nonzero(mask)
    todo = set(zip(ys.tolist(), xs.tolist()))
    while todo:
        stack, n = [todo.pop()], 0
        y0 = x0 = 1 << 30
        y1 = x1 = -1
        while stack:
            y, x = stack.pop()
            n += 1
            lab[y, x] = len(out) + 1
            y0, y1, x0, x1 = min(y0, y), max(y1, y), min(x0, x), max(x1, x)
            for ny in (y - 1, y, y + 1):
                for nx in (x - 1, x, x + 1):
                    if (ny, nx) in todo:
                        todo.remove((ny, nx))
                        stack.append((ny, nx))
        out.append((n, (x0, y0, x1 + 1, y1 + 1)))
    return sorted(out, reverse=True)


def excess(panel, seen, noise):
    """What the photo's panel differs by from the drawing `seen`, less the allowance: the camera's noise, and near an
    edge a part of the edge (a quarter of a pixel of misregistration, the lens' blur changing over the panel)."""
    d = panel - seen
    d = d - np.median(d, axis=(0, 1))  # the room's light in the dark parts
    lo = hi = seen
    for ax in (0, 1):
        lo = np.minimum(np.minimum(np.roll(lo, 1, ax), np.roll(lo, -1, ax)), lo)
        hi = np.maximum(np.maximum(np.roll(hi, 1, ax), np.roll(hi, -1, ax)), hi)
    # bright fills carry the stripes of two pixel grids, whichever channel they are bright in, and shine on what is
    # beside them; the front's edge shades the panel's outer pixels
    top = seen.max(-1, keepdims=True)
    x, y = _place()
    shade = np.maximum(np.clip(1 - (1 - np.abs(x)) * W / 24, 0, 1), np.clip(1 - (1 - np.abs(y)) * H / 24, 0, 1))  # within 12 px
    allow = 2 * noise + 0.3 * (hi - lo) + 0.05 * top + 0.1 * np.maximum(top - 100, 0) + 0.1 * box(box(seen, 5), 5) + 0.1 * shade[..., None] * top
    e = np.sign(d) * np.maximum(np.abs(d) - allow, 0)
    e = blur(e, 1.0)
    for ax in (0, 1):  # the outermost pixels are half bezel in the photo: a difference there must be plain
        e = np.moveaxis(e, ax, 0)
        e[:EDGE] *= 0.3
        e[-EDGE:] *= 0.3
        e = np.moveaxis(e, 0, ax)
    return e, d


def under_rim(panel, want, deep=7):
    """Where the radio's front hides the panel's edge from the camera, from a photograph of a white screen (`want`
    its picture): places within `deep` pixels of the edge that are white in the picture and dark in the photograph,
    against the panel just inside. A row the firmware left black would look the same, but it would run along a row of
    pixels; the rim's edge doesn't."""
    g, w = grey(panel), grey(want)
    ref = np.stack([np.roll(box(g, 3), (dy, dx), (0, 1)) for dy, dx in ((14, 0), (-14, 0), (0, 14), (0, -14))]).max(0)
    y, x = np.mgrid[0:H, 0:W]
    edge = np.minimum(np.minimum(x, W - 1 - x), np.minimum(y, H - 1 - y)) < deep
    pale = box((w < w.max() * 0.9).astype(float), 1) < 0.01  # no text there
    dark = edge & pale & (g < 0.86 * ref)
    return box(dark.astype(float), 2) > 0.1  # and the pixels beside it, where the lens mixes the two


def mirrored(panel, want, over=40):
    """Whether the panel mirrors the room (a lamp or a window on, someone in front): its dark places, away from anything
    lit, have light on them. Such a photograph says little about the panel and shows the room: it is never kept."""
    dark = box((want.max(-1) > 20).astype(float), 3) < 0.01
    if dark.sum() < 1500:  # a bright page: its middle red against the brightest
        red = panel[..., 0][box((want.min(-1) < 200).astype(float), 3) < 0.01]
        return bool(len(red) > 1500 and np.percentile(red, 98) - np.median(red) > 2 * over)
    return bool(np.percentile(panel[..., 0][dark], 95) > over)


def compare(panel, seen, noise=3.0, masks=(), rim=None):
    """The photo's panel against the simulator's picture as the camera would see it: dict(ok, clumps: the differences
    as (pixels, box), masked: those inside a mask with its reason, heat: the picture of the excess)."""
    e, _ = excess(panel, seen, noise)
    heat = np.abs(e).max(-1)
    # A mask hides only what is under it (and the lens's blur, 2 px round it): a difference reaching out of one counts.
    if rim is not None:
        heat = np.where(rim, 0, heat)
    hot, open_, masked = heat > LIMIT, [], []
    clear = np.ones_like(hot)
    for m in masks:
        x0, y0, x1, y1 = (int(v) for v in m["box"])
        part = (slice(max(0, y0 - 2), y1 + 2), slice(max(0, x0 - 2), x1 + 2))
        under = np.zeros_like(hot)
        under[part] = hot[part]
        masked += [(n, box, m["why"]) for n, box in clumps(under & clear) if n >= CLUMP]
        clear[part] = False
    # one pixel wide is the side of a line drawn where it should be: a line gone or moved is wider through the lens
    open_ = [(n, b) for n, b in clumps(hot & clear) if n >= CLUMP and min(b[2] - b[0], b[3] - b[1]) > 1]
    return dict(ok=not open_, clumps=open_, masked=masked, heat=heat)
