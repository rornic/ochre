#!/usr/bin/env python3
"""Leaves, ground flora and shrubs as 512px RGBA painted layers: assets/textures/materials/<name>.png, see `Tile::foliage_layer`.

    python lora_paint.py Leaves --tag l --seeds 1 2 3 4 --prompt "..."   # SDXL candidates, as for any painted tile
    python foliage.py --leaves 4            # holes cut from the dark gaps of out/sdxl/Leaves_l4.png, greyscale for the tint
    python foliage.py                       # draws the flora over that paint, installs every layer, rewrites their block_mean rows

Leaves tile every block, so the layer is seamless and its holes are the painted gaps between leaf clumps. Plants are one
sprite across their quad: SD can't draw a lone plant on transparency, so their silhouettes are drawn as tapered brush strokes at
2x and filled with the painting's tone, which keeps the painted look and gives clean anti-aliased edges. Greyscale ones (grass,
fern, leaves) are tinted by the climate, so are levelled to the mean the tint assumes.
"""
import argparse
import re
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter
from scipy import ndimage

from generate import HERE, OUT, TILES
from lora_paint import SDXL_OUT, linear, srgb, wrap_blur

DEST = HERE / "../../../assets/textures/materials"
SHADER = HERE / "../../../assets/shaders/block_texture.wesl"
FOLIAGE_OUT = OUT / "foliage"
SIZE, SS = 512, 2
N = SIZE * SS
LEAF_MEAN = 0.25  # LEAF_TEXTURE_MEAN in crates/ochre-base/src/biome/mod.rs, linear
GRASS_MEAN = 0.5  # GRASS_TEXTURE_MEAN
FERN_MEAN = 0.3  # a darker fern, as the atlas tile was
SHRUB_MEAN = 0.27  # shrubs are clearly darker than the grass they stand in
FEATHER_MEAN = 0.62  # a feather grass's silky plumes are paler than the grass whose tint it takes
HOLES = 0.3  # share of a leaf layer that is gap


def smooth(x, lo, hi):
    t = np.clip((x - lo) / (hi - lo), 0, 1)
    return t * t * (3 - 2 * t)


def level(a, mask, target):
    """Scale a greyscale layer's linear light so its opaque texels average `target`."""
    lin = linear(a / 255)
    lin = lin * (target / lin[mask].mean())
    return np.clip(srgb(np.clip(lin, 0, 1)) * 255, 0, 255)


def fill_clear(rgb, alpha):
    """Clear texels take the colour of the opaque ones round them, so bilinear lookups and mips don't bleed a dark edge in."""
    weight = wrap_blur(alpha, 25) + 1e-4
    for c in range(3):
        near = wrap_blur(rgb[..., c] * alpha, 25) / weight
        rgb[..., c] = np.where(alpha > 0.999, rgb[..., c], np.where(alpha > 0.0, rgb[..., c], near))
    return rgb


def bleed(rgb, alpha):
    """Every clear texel takes the colour of the nearest drawn one, however far, so that no mip or bilinear lookup near an edge finds black.
    `fill_clear` reaches only so far, and a big sprite with a lot of empty canvas has texels past that, which a blurred alpha cut draws at a distance."""
    solid = alpha > 0.02
    nearest = ndimage.distance_transform_edt(~solid, return_distances=False, return_indices=True)
    return np.where(solid[..., None], rgb, rgb[nearest[0], nearest[1]])


def leaves(src):
    """Holes where the painting is darkest, once its veins and edges are blurred away, so they are leaf-shaped gaps."""
    img = np.asarray(Image.open(src).convert("RGB"), np.float32)
    luma = img.mean(-1) / 255
    gap = wrap_blur(luma, 11)
    cut = np.quantile(gap, HOLES)
    alpha = smooth(gap, cut - 0.012, cut + 0.012)
    paint = luma * 255
    mid = wrap_blur(paint, 64)
    grey = mid + (paint - mid) * 0.8  # a little less contrast, so the sun and the painterly lighting do the shading
    opaque = alpha > 0.5
    grey = level(grey + 0 * alpha, opaque, LEAF_MEAN)
    rgb = fill_clear(np.repeat(grey[..., None], 3, -1), alpha)
    return np.dstack([rgb, alpha * 255]).round().clip(0, 255).astype(np.uint8)


class Canvas:
    """Strokes drawn at 2x, as colour and coverage, then brought down to 512 premultiplied."""

    def __init__(self):
        self.rgb = Image.new("RGB", (N, N), (0, 0, 0))
        self.mask = Image.new("L", (N, N), 0)
        self.rgbd, self.maskd = ImageDraw.Draw(self.rgb), ImageDraw.Draw(self.mask)
        self.narrow = 1.0  # strokes are drawn this much nearer the middle, so a wide plant's leaves end inside the canvas
        self.cut = 0  # strokes the sides cut off straight, which a lone plant seen up close mustn't have

    def poly(self, pts, colour):
        pts = [(256 + (x - 256) * self.narrow, y) for x, y in pts]
        self.cut += any(x < 10 or x > SIZE - 11 or y < 10 for x, y in pts)
        # kept off the top and sides, which a clamped sprite lookup must find clear
        pts = [(min(max(x, 10), SIZE - 11) * SS, max(y, 10) * SS) for x, y in pts]
        self.rgbd.polygon(pts, fill=colour)
        self.maskd.polygon(pts, fill=255)

    def ellipse(self, cx, cy, rx, ry, colour, angle=0.0, steps=28):
        t = np.linspace(0, 2 * np.pi, steps, endpoint=False)
        ca, sa = np.cos(angle), np.sin(angle)
        self.poly([(cx + rx * np.cos(a) * ca - ry * np.sin(a) * sa, cy + rx * np.cos(a) * sa + ry * np.sin(a) * ca) for a in t], colour)

    def finish(self, paint, softness=1.4):
        """RGBA uint8: coverage softened a touch like a brush's edge, colour modulated by `paint`, a 512px painting's luminance."""
        mask = self.mask.filter(ImageFilter.GaussianBlur(softness * SS)).resize((SIZE, SIZE), Image.LANCZOS)
        alpha = np.asarray(mask, np.float32) / 255
        rgb = np.asarray(self.rgb, np.float32)
        pre = Image.fromarray(np.clip(rgb * (np.asarray(self.mask, np.float32)[..., None] / 255), 0, 255).astype(np.uint8))
        pre = np.asarray(pre.filter(ImageFilter.GaussianBlur(softness * SS)).resize((SIZE, SIZE), Image.LANCZOS), np.float32)
        out = pre / np.maximum(alpha[..., None], 1e-3)
        out = out * (0.78 + 0.44 * paint[..., None])  # brush-stroke variation, +-22%
        out = bleed(np.clip(out, 0, 255), alpha)
        return out, alpha


def curve(x0, y0, x1, y1, bend, t):
    """A quadratic bezier from (x0, y0) to (x1, y1), its middle pushed sideways by `bend`."""
    cx, cy = (x0 + x1) / 2 + bend, (y0 + y1) / 2
    return ((1 - t) ** 2 * x0 + 2 * (1 - t) * t * cx + t * t * x1, (1 - t) ** 2 * y0 + 2 * (1 - t) * t * cy + t * t * y1)


def stroke(cv, x0, y0, x1, y1, bend, w0, w1, tone0, tone1, rgb=None, steps=14, path=None):
    """A tapered brush stroke, root to tip, `tone` greys or `rgb` (root, tip) colours, along `path` (points) when given."""
    pts = path or [curve(x0, y0, x1, y1, bend, i / steps) for i in range(steps + 1)]
    steps = len(pts) - 1
    for i in range(steps):
        t = (i + 0.5) / steps
        (ax, ay), (bx, by) = pts[i], pts[i + 1]
        d = np.array([bx - ax, by - ay])
        d = d / (np.linalg.norm(d) + 1e-6)
        n = np.array([-d[1], d[0]])
        wa, wb = w0 + (w1 - w0) * i / steps, w0 + (w1 - w0) * (i + 1) / steps
        if rgb is None:
            v = tone0 + (tone1 - tone0) * t
            colour = (int(v), int(v), int(v))
        else:
            colour = tuple(int(rgb[0][k] + (rgb[1][k] - rgb[0][k]) * t) for k in range(3))
        cv.poly([(ax + n[0] * wa, ay + n[1] * wa), (bx + n[0] * wb, by + n[1] * wb), (bx - n[0] * wb, by - n[1] * wb), (ax - n[0] * wa, ay - n[1] * wa)], colour)


def tall_grass(rng, cv):
    for _ in range(13):
        x = rng.uniform(50, 462)
        h = rng.uniform(300, 500)
        lean = rng.uniform(-90, 90) + (x - 256) * 0.35
        tone = rng.uniform(-18, 18)
        stroke(cv, x, 511, x + lean, 511 - h, lean * 0.35, rng.uniform(13, 21), 1.2, 110 + tone, 225 + tone)


def short_grass(rng, cv):
    for _ in range(17):
        x = rng.uniform(30, 482)
        h = rng.uniform(110, 250)
        lean = rng.uniform(-50, 50) + (x - 256) * 0.2
        tone = rng.uniform(-20, 20)
        stroke(cv, x, 511, x + lean, 511 - h, lean * 0.3, rng.uniform(12, 19), 1.2, 125 + tone, 220 + tone)


def seed_grass(rng, cv):
    short_grass(rng, cv)
    for x in rng.choice(np.arange(80, 440, 30), size=4, replace=False):
        h = rng.uniform(340, 480)
        lean = rng.uniform(-60, 60)
        stroke(cv, x, 511, x + lean, 511 - h, lean * 0.3, 7, 3, 120, 190)
        tx, ty = curve(x, 511, x + lean, 511 - h, lean * 0.3, 1.0)
        for k in range(5):  # the head: pale seeds climbing the stalk's tip
            cv.ellipse(tx + (k % 2 - 0.5) * 9, ty + 22 + k * 20, 10, 17, (238, 238, 238), angle=0.25 * (k % 2 - 0.5))


def feather_grass(rng, cv):
    """A tussock of narrow blades with tall stems, each ending in a plume of a few broad, tapering locks that arch out and fall like hair: the steppe's grass.
    The shader blurs alpha by distance and cuts it at a lower coverage, so anything much under 12 texels wide merges into a blob: the locks are bold, with gaps."""
    for _ in range(9):  # narrow blades round the base, arching over
        x = rng.uniform(70, 440)
        h = rng.uniform(130, 260)
        lean = rng.uniform(-50, 50) + (x - 256) * 0.25
        tone = rng.uniform(-15, 15)
        stroke(cv, x, 511, x + lean, 511 - h, lean * 0.45, rng.uniform(8, 12), 1.5, 115 + tone, 185 + tone)
    for x in rng.choice(np.arange(110, 410, 50), size=4, replace=False):  # the flowering stems
        h = rng.uniform(300, 430)
        lean = rng.uniform(-55, 55) + (x - 256) * 0.2
        stroke(cv, x, 511, x + lean, 511 - h, lean * 0.35, 6.5, 3.5, 125, 190)
        tx, ty = curve(x, 511, x + lean, 511 - h, lean * 0.35, 1.0)
        # the plume falls toward the middle of the sprite, mostly, so it stays on the canvas
        side = (-1 if tx > 256 else 1) * (1 if rng.uniform() < 0.8 else -1)
        for k in range(5):  # locks: out from the tip, then down under their own length, each its own way
            share = k / 4
            reach = 40 + 90 * share + rng.uniform(-12, 12)
            fall = 190 - 60 * share + rng.uniform(-20, 20)
            ex, ey = tx + side * reach, ty + fall
            ctrl = (tx + side * reach * rng.uniform(0.7, 1.15), ty - rng.uniform(25, 70))
            pts = [((1 - t) ** 2 * tx + 2 * (1 - t) * t * ctrl[0] + t * t * ex, (1 - t) ** 2 * ty + 2 * (1 - t) * t * ctrl[1] + t * t * ey) for t in np.linspace(0, 1, 14)]
            stroke(cv, 0, 0, 0, 0, 0, rng.uniform(6.5, 9.5), 2.0, 205, 250, path=pts)


def fern(rng, cv):
    for lean in (-260, -95, 70, 255):
        top_x = 256 + lean * 0.9
        top_y = rng.uniform(70, 150) + abs(lean) * 0.25
        bend = np.sign(lean) * rng.uniform(40, 80)
        stroke(cv, 256 + np.sign(lean) * 12, 511, top_x, top_y, bend, 7, 2, 105, 150)
        for i in range(2, 16):
            t = i / 16
            x, y = curve(256 + np.sign(lean) * 12, 511, top_x, top_y, bend, t)
            nx, ny = curve(256 + np.sign(lean) * 12, 511, top_x, top_y, bend, t + 0.04)
            d = np.array([nx - x, ny - y])
            d = d / (np.linalg.norm(d) + 1e-6)
            n = np.array([-d[1], d[0]])
            length = 95 * (1 - t) ** 0.8 + 18
            for side in (-1, 1):
                tip = (x + (n[0] * side * 0.95 + d[0] * 0.55) * length, y + (n[1] * side * 0.95 + d[1] * 0.55) * length)
                stroke(cv, x, y, tip[0], tip[1], 0, 11 * (1 - t * 0.5), 1.5, 120 + 60 * t, 160 + 60 * t, steps=6)


def mix(a, b, t):
    return tuple(a[k] + (b[k] - a[k]) * t for k in range(3))


def petal(cv, x, y, angle, length, width, base, tip, veins=0.0):
    """A petal from its root (x, y) out along `angle`: painted in layers that shrink toward the tip, dark at the root and light at the edge, so it shades like a brush loaded twice."""
    ca, sa = np.cos(angle), np.sin(angle)
    layers = 7
    for i in range(layers):
        f = i / (layers - 1)
        mid = length * (0.5 + 0.2 * f)
        cv.ellipse(x + ca * mid, y + sa * mid, length * 0.5 * (1 - 0.5 * f), width * 0.5 * (1 - 0.4 * f), tuple(int(c) for c in mix(base, tip, f)), angle=angle, steps=22)
    if veins:
        dark = mix(base, (0, 0, 0), 0.35)
        for k in (-1, 0, 1):
            stroke(cv, x + ca * length * 0.12, y + sa * length * 0.12, x + ca * length * 0.78 - sa * k * width * 0.1, y + sa * length * 0.78 + ca * k * width * 0.1, 0, veins, 0.8, 0, 0, rgb=(dark, mix(dark, tip, 0.5)), steps=5)


def stem(cv, x, y0, x1, y1, bend, w0=5.5, w1=3.0):
    """A thin greyscale stem, which the climate tints like the grass round it (`stem_tint` in `foliage.wesl`)."""
    stroke(cv, x, y0 + 14, x1, y1, bend, w0, w1, 118, 178)  # starts under the canvas so its foot reaches the last row


def blade(cv, x, y, side, length, rise, rng):
    """A narrow greyscale leaf leaving a stem and arching up and out."""
    stroke(cv, x, y, x + side * length, y - rise, side * length * 0.18, rng.uniform(6.5, 9), 1.2, rng.uniform(110, 135), rng.uniform(170, 200), steps=9)


def poppy_head(cv, x, y, size, rng, seen=1.0):
    """Four broad crinkled petals round a dark pod, the near ones painted over the far, flattened by `seen` when tipped away."""
    for k in range(4):
        a = k * np.pi / 2 + 0.5 + rng.uniform(-0.2, 0.2)
        far = np.sin(a) < 0
        base = (150, 18, 20) if far else (176, 26, 24)
        tip = (222, 58, 44) if far else (240, 80, 56)
        petal(cv, x, y + 4, a, size * rng.uniform(0.95, 1.1), size * 0.95, base, tip, veins=1.6)
    cv.ellipse(x, y + 2, size * 0.22, size * 0.2, (52, 30, 28))
    cv.ellipse(x - 1, y, size * 0.12, size * 0.11, (84, 56, 40))


def poppy(rng, cv):
    for x, top, size in ((200, 118, 66), (330, 204, 58)):
        lean = rng.uniform(-12, 12)
        stem(cv, x, 511, x + lean, top + 14, rng.uniform(-22, 22))
        blade(cv, x + lean * 0.05, 511 - (511 - top) * 0.3, rng.choice((-1, 1)), 104, 78, rng)
        poppy_head(cv, x + lean, top, size, rng)
    # a nodding bud, hooked over on its stem
    stem(cv, 270, 511, 262, 292, 26, 4.5, 3.0)
    stroke(cv, 262, 292, 276, 262, 12, 3.0, 3.0, 150, 160)
    for i, f in enumerate((0, 1, 2, 3, 4)):
        cv.ellipse(278, 270 + f * 2, 15 - f * 1.5, 22 - f * 2, tuple(int(c) for c in mix((136, 36, 28), (206, 70, 44), f / 4)), angle=1.2)


def dandelion(rng, cv):
    for x in np.linspace(80, 430, 9):  # a toothed rosette, narrow and grey
        h = rng.uniform(70, 130) * (1.4 - abs(x - 256) / 400)
        stroke(cv, x, 511, x + rng.uniform(-40, 40), 511 - h, rng.uniform(-15, 15), rng.uniform(14, 20), 1.5, rng.uniform(110, 130), rng.uniform(170, 200), steps=8)
    for x, top, size in ((196, 156, 64), (330, 252, 56)):
        lean = rng.uniform(-10, 10)
        stem(cv, x, 511, x + lean, top + 12, rng.uniform(-18, 18), 6.0, 3.5)
        for ring, (count, reach, wide, base, tip) in enumerate(((20, 1.0, 0.16, (206, 140, 14), (246, 204, 52)), (14, 0.7, 0.2, (224, 164, 20), (252, 222, 90)))):
            for k in range(count):  # a ring of narrow ligules, the inner ring turned half a step and shorter
                a = (k + 0.5 * ring) * 2 * np.pi / count + rng.uniform(-0.05, 0.05)
                petal(cv, x + lean + np.cos(a) * 6, top + np.sin(a) * 6, a, size * reach * rng.uniform(0.9, 1.08), size * wide, base, tip)
        cv.ellipse(x + lean, top, size * 0.2, size * 0.2, (214, 150, 16))
        cv.ellipse(x + lean - 2, top - 2, size * 0.1, size * 0.1, (236, 186, 40))


def steppe_flower(rng, cv):
    """Slender stems each ending in a small round cluster of dusty lilac florets, over a few narrow grey blades: muted, so it sits quietly in dry grass."""
    for _ in range(7):  # narrow blades, tinted by the dry steppe
        x = rng.uniform(80, 430)
        lean = rng.uniform(-40, 40) + (x - 256) * 0.2
        stroke(cv, x, 511, x + lean, 511 - rng.uniform(90, 190), lean * 0.4, rng.uniform(8, 12), 1.5, rng.uniform(105, 125), rng.uniform(160, 190))
    for x, top in ((rng.uniform(130, 190), rng.uniform(150, 190)), (rng.uniform(240, 290), rng.uniform(260, 300)), (rng.uniform(350, 400), rng.uniform(190, 230))):
        lean = rng.uniform(-25, 25)
        stem(cv, x, 511, x + lean, top + 18, lean * 0.4, 4.5, 3.0)
        hx = x + lean
        spots = sorted(((rng.uniform(-1, 1), rng.uniform(-1, 0.9)) for _ in range(40)), key=lambda p: p[1])
        spots = [p for p in spots if p[0] ** 2 + p[1] ** 2 < 1][:13]
        for px, py in spots:  # florets back to front, the lower ones nearer and paler
            f = (py + 1) / 2
            cv.ellipse(hx + px * 36, top + py * 30, rng.uniform(15, 19), rng.uniform(13, 17), tuple(int(c) for c in mix((142, 98, 184), (206, 168, 232), f)), angle=rng.uniform(0, 3))
        cv.ellipse(hx, top + 3, 14, 13, (214, 184, 236))


def leaf(cv, x, y, length, width, angle, tone, rgb=None):
    """A rounded leaf from its base at (x, y) out along `angle`, a grey of `tone` or `rgb` scaled by it."""
    colour = (int(tone),) * 3 if rgb is None else tuple(int(min(c * tone / 150, 255)) for c in rgb)
    cv.ellipse(x + np.cos(angle) * length / 2, y + np.sin(angle) * length / 2, length / 2, width / 2, colour, angle=angle, steps=22)


SHRUB_STEM = (58, 46, 36)  # a woody brown, kept as drawn while the climate tints the leaves


def branch(rng, cv, x, y, angle, length, width, depth, tips):
    """A woody stem from (x, y) up along `angle`, forking `depth` more times; its tips and upper joints go in `tips`."""
    bend = rng.uniform(-0.25, 0.25) * length
    x1, y1 = x + np.cos(angle) * length, y + np.sin(angle) * length
    tone = lambda f: tuple(int(c * f) for c in SHRUB_STEM)
    stroke(cv, x, y, x1, y1, bend, width, width * 0.7, 0, 0, rgb=(tone(0.8), tone(1.05)))
    tips.append((x1, y1, angle, depth))
    if depth > 0:
        for side in (-1, 1):
            branch(rng, cv, x1, y1, angle + side * rng.uniform(0.2, 0.42), length * rng.uniform(0.55, 0.75), width * 0.7, depth - 1, tips)


def shrub(rng, cv):
    """A woody bush: thin stems fanning up from its foot and forking, with clumps of leaves along their upper parts and tips, gaps low down where the stems show."""
    cv.narrow = 0.66
    tips = []
    for k in range(6):
        a = -np.pi / 2 + (k - 2.5) * 0.2 + rng.uniform(-0.08, 0.08)
        branch(rng, cv, 256 + rng.uniform(-30, 30), 506, a, rng.uniform(160, 200), 5.0, 2, tips)
    # back to front by depth into the bush, so nearer, lighter clumps lie over the darker ones behind
    clumps = []
    for x, y, angle, depth in tips:
        n = 14 if depth == 0 else 9
        for _ in range(n):
            r = rng.uniform(0, 30 if depth == 0 else 20)
            t = rng.uniform(0, 2 * np.pi)
            clumps.append((x + np.cos(t) * r, y + np.sin(t) * r * 0.8, angle, rng.uniform(0, 1)))
    clumps.sort(key=lambda c: c[3])
    for x, y, angle, near in clumps:
        if y > 470:
            continue
        up = 1 - (y - 60) / 410  # lighter up the bush, as the sky lights its top
        tone = 70 + 70 * up + 46 * near + rng.uniform(-14, 14)
        leaf(cv, x, y, rng.uniform(30, 50), rng.uniform(12, 19), angle + rng.uniform(-1.2, 1.2), tone)


def twig(rng, cv, x, y, angle, length, width, leaves, forks, jobs):
    """A leafy twig from (x, y) along `angle`: a bowed stem with whole leaves growing off it in turn from side to side and one at its tip, and `forks` side twigs. Leaves go in `jobs`, to paint over the wood."""
    bend = rng.uniform(-0.16, 0.16) * length
    x1, y1 = x + np.cos(angle) * length, y + np.sin(angle) * length
    tone = lambda f: tuple(int(c * f) for c in SHRUB_STEM)
    stroke(cv, x, y, x1, y1, bend, width, width * 0.35, 0, 0, rgb=(tone(0.8), tone(1.1)))
    for i in range(leaves):
        t = 0.22 + 0.78 * i / max(leaves - 1, 1)
        lx, ly = curve(x, y, x1, y1, bend, t)
        side = -1 if i % 2 else 1
        out = angle + (side * rng.uniform(0.65, 1.1) if i < leaves - 1 else rng.uniform(-0.2, 0.2))
        jobs.append((lx, ly, out, rng.uniform(50, 70) * (1.05 - 0.3 * t), rng.uniform(0, 1)))
    for k in range(forks):
        t = 0.28 + 0.5 * (k + rng.uniform(0, 0.5)) / max(forks, 1)
        fx, fy = curve(x, y, x1, y1, bend, t)
        side = -1 if k % 2 else 1
        twig(rng, cv, fx, fy, angle + side * rng.uniform(0.5, 0.85), length * rng.uniform(0.42, 0.6), width * 0.6, max(leaves - 3, 4), 0, jobs)


def pointed_leaf(cv, x, y, angle, length, tone):
    """A whole leaf on a short stalk: widest a third of the way up, pointed at its tip, one half in shade, a pale rib down it."""
    ca, sa = np.cos(angle), np.sin(angle)
    at = lambda f, w: (x + ca * length * f - sa * length * w, y + sa * length * f + ca * length * w)
    edge = [(0.08, 0.0), (0.2, 0.13), (0.38, 0.21), (0.6, 0.17), (0.82, 0.07), (1.0, 0.0)]
    grey = lambda v: (int(np.clip(v, 0, 255)),) * 3
    cv.poly([at(f, w) for f, w in edge] + [at(0.08, 0)], grey(tone))
    cv.poly([at(f, -w) for f, w in edge] + [at(0.08, 0)], grey(tone * 0.8))
    stroke(cv, *at(0.0, 0), *at(0.85, 0), 0, 1.7, 0.7, tone * 1.15, tone * 1.2, steps=3)


def spray_of(rng, cv, stems):
    """A leafy branch held out from a bush's stem, its foot at the middle of the canvas's: `stems` are each (angle off upright, length, leaves, side twigs)."""
    cv.narrow = 0.76
    jobs = []
    for angle, length, leaves, forks in stems:
        twig(rng, cv, 256, 508, -np.pi / 2 + angle, length, 6.0, leaves, forks, jobs)
    jobs.sort(key=lambda j: j[4])
    for x, y, angle, length, near in jobs:
        pointed_leaf(cv, x, y, angle, length * 1.35, 96 + 62 * near + 26 * (1 - y / SIZE) + rng.uniform(-10, 10))


def spray(rng, cv):
    """A long branch forking up its length."""
    spray_of(rng, cv, [(0.0, 400, 11, 5), (0.42, 270, 8, 2), (-0.45, 250, 8, 2)])


def spray_wide(rng, cv):
    """Three branches fanning from one foot."""
    spray_of(rng, cv, [(0.05, 330, 10, 4), (0.52, 290, 8, 3), (-0.5, 290, 8, 3)])


HEATH_LEAF, HEATH_STEM, HEATH_FLOWER = (104, 56, 44), (69, 37, 29), (150, 81, 63)  # a deep reddish brown, muted as a tundra's scrub is


def heath(rng, cv):
    """Low reddish-brown scrub: a dense flat dome of small leaves, lighter on top, with muted rust flowers dotted over its crown.
    It keeps its own colour, not the climate's grass tint, and is a mat for a cluster to make a carpet of, not arms."""
    cx, cy, rx, ry = 256, 430, 238, 112
    for _ in range(3):  # a few woody stems under it
        x = cx + rng.uniform(-60, 60)
        stroke(cv, x, 511, x + rng.uniform(-20, 20), 470, rng.uniform(-8, 8), 12, 7, 0, 0, rgb=(HEATH_STEM, HEATH_STEM))
    cv.ellipse(cx, cy + 22, rx * 0.8, ry * 0.8, tuple(int(c * 0.55) for c in HEATH_LEAF))  # shade deep inside, so it isn't hollow
    spots = []
    while len(spots) < 520:
        x, y = rng.uniform(-1, 1), rng.uniform(-1, 1)
        if x * x + y * y <= 1 and y < 0.85:
            spots.append((x, y))
    spots.sort(key=lambda p: -(p[1] * 0.7 - (p[0] ** 2 + p[1] ** 2) * 0.5))
    for x, y in spots:
        out = np.arctan2(y * 0.8 - 0.35, x)
        edge = min(np.hypot(x, y), 1.0)
        tone = 92 + 70 * (0.5 - y * 0.5) + 30 * edge + rng.uniform(-14, 14)
        leaf(cv, cx + x * rx, cy + y * ry, rng.uniform(26, 44), rng.uniform(9, 14), out + rng.uniform(-0.7, 0.7), tone, HEATH_LEAF)
    for _ in range(26):  # flowers over the crown
        a = rng.uniform(0, np.pi)
        r = rng.uniform(0.05, 0.95)
        fx, fy = cx + np.cos(a) * r * rx * 0.95, cy - np.sin(a) * r * ry * 0.95 - 6
        cv.ellipse(fx, fy, rng.uniform(7, 11), rng.uniform(7, 11), tuple(int(c * rng.uniform(0.85, 1.1)) for c in HEATH_FLOWER))


DRAW = {"TallGrass": tall_grass, "Fern": fern, "Poppy": poppy, "Dandelion": dandelion, "ShortGrass": short_grass, "SeedGrass": seed_grass, "Shrub": shrub, "Heath": heath, "FeatherGrass": feather_grass, "SteppeFlower": steppe_flower, "Spray": spray, "SprayWide": spray_wide}
STEMMED = {"Poppy", "Dandelion", "SteppeFlower", "Shrub", "Spray", "SprayWide"}  # coloured heads over greyscale stems and leaves, which the climate tints
GREY = {"TallGrass": GRASS_MEAN, "Fern": FERN_MEAN, "ShortGrass": GRASS_MEAN, "SeedGrass": GRASS_MEAN, "FeatherGrass": FEATHER_MEAN}
STEM_MEAN = {"Shrub": SHRUB_MEAN, "Spray": SHRUB_MEAN, "SprayWide": SHRUB_MEAN}  # a stemmed plant's grey parts levelled to this rather than the grass's


def file_name(tile):
    return re.sub(r"(?<!^)(?=[A-Z])", "_", tile).lower()


def paint_noise(src):
    """A painting's luminance, 0..1 around 0.5, tiled to the canvas, as the brush-stroke variation."""
    luma = np.asarray(Image.open(src).convert("L"), np.float32) / 255
    mid = wrap_blur(luma, 48)
    return np.clip(0.5 + (luma - mid) * 2.0, 0, 1)


def flora(name, seed, paint):
    cv = Canvas()
    DRAW[name](np.random.default_rng(seed), cv)
    assert name not in STEM_MEAN or cv.cut == 0, f"{name}: {cv.cut} strokes run off the canvas, which cuts them off straight"
    rgb, alpha = cv.finish(paint)
    if name in GREY:
        grey = rgb.mean(-1)
        grey = level(grey, alpha > 0.5, GREY[name])
        rgb = bleed(np.repeat(grey[..., None], 3, -1), alpha)
    if name in STEMMED:
        rgb = level_stems(rgb, alpha, STEM_MEAN.get(name, GRASS_MEAN))
    return np.dstack([rgb, alpha * 255]).round().clip(0, 255).astype(np.uint8)


def level_stems(rgb, alpha, mean=GRASS_MEAN):
    """The greyscale texels (a saturation under 0.1 or so, as `stem_tint` reads them) averaging `mean` in linear light, so the grass's tint colours them as it does the grass."""
    lin = linear(rgb / 255)
    hi, lo = lin.max(-1), lin.min(-1)
    grey = 1 - smooth((hi - lo) / np.maximum(hi, 1e-3), 0.1, 0.3)
    solid = (alpha > 0.5) & (grey > 0.99)
    factor = mean / lin[solid].mean()
    lin = lin * (1 + (factor - 1) * grey)[..., None]
    return bleed(np.clip(srgb(np.clip(lin, 0, 1)) * 255, 0, 255), alpha)


def opaque_mean(a):
    drawn = a[..., 3] >= 128
    return linear(a[..., :3][drawn].astype(np.float32) / 255).mean(0)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--leaves", type=int, help="the Leaves_l<seed> candidate to cut holes in")
    ap.add_argument("--seed", type=int, default=3, help="the flora's brush seed")
    ap.add_argument("--paint", default="Leaves_l1", help="a painting in out/sdxl whose tone varies the strokes")
    ap.add_argument("--paint-file", help="a painting by path instead, as the committed assets/textures/materials/grass_top.png")
    ap.add_argument("--only", choices=list(DRAW), help="draw just this plant, leaving the others' layers as committed")
    args = ap.parse_args()
    FOLIAGE_OUT.mkdir(parents=True, exist_ok=True)
    if args.leaves:
        Image.fromarray(leaves(SDXL_OUT / f"Leaves_l{args.leaves}.png"), "RGBA").save(FOLIAGE_OUT / "Leaves.png")
    paint = paint_noise(Path(args.paint_file) if args.paint_file else SDXL_OUT / f"{args.paint}.png")
    for i, name in enumerate(DRAW):
        if args.only in (None, name):
            Image.fromarray(flora(name, args.seed + i, paint), "RGBA").save(FOLIAGE_OUT / f"{name}.png")
    DEST.mkdir(exist_ok=True)
    means = {}
    for name in [args.only] if args.only else ["Leaves", *DRAW]:
        a = np.asarray(Image.open(FOLIAGE_OUT / f"{name}.png").convert("RGBA"))
        assert a.shape == (SIZE, SIZE, 4), f"{name} is {a.shape}, layers are 512x512"
        means[name] = opaque_mean(a)
        Image.fromarray(a, "RGBA").save(DEST / f"{file_name(name)}.png")
    row = -1

    def mean_row(m):
        global row
        row += 1
        name = TILES[row]["name"]
        return "vec3<f32>(%.4f, %.4f, %.4f)" % tuple(means[name]) if name in means else m.group(0)

    lines = [re.sub(r"vec3<f32>\([^)]*\)", mean_row, l, count=1) if l.strip().startswith("vec3<f32>(") else l for l in SHADER.read_text().splitlines()]
    assert row + 1 == len(TILES), f"block_texture.wesl has {row + 1} vec3 rows, expected one per tile"
    text = "\n".join(lines) + "\n"
    if text != SHADER.read_text():
        SHADER.write_text(text)
    # a contact sheet: each layer over mid green and sky, leaves 2x2 to show the repeat
    sheet = Image.new("RGB", (len(means) * 520, 1040), (120, 160, 200))
    for i, name in enumerate(means):
        a = Image.open(DEST / f"{file_name(name)}.png").convert("RGBA")
        for j, back in enumerate(((70, 110, 60), (150, 190, 230))):
            tile = Image.new("RGB", (512, 512), back)
            if name in GREY or name == "Leaves":  # tinted to a leafy green the way the climate would
                g = np.asarray(a, np.float32)
                g[..., :3] *= np.array([0.32, 0.75, 0.22]) / 0.35
                tile.paste(Image.fromarray(np.clip(g, 0, 255).astype(np.uint8), "RGBA"), (0, 0), Image.fromarray(np.clip(g, 0, 255).astype(np.uint8), "RGBA"))
            elif name in STEMMED:  # the stems take the tint, the heads keep their colour, as `stem_tint` does
                g = np.asarray(a, np.float32)
                lin = linear(g[..., :3] / 255)
                grey = 1 - smooth((lin.max(-1) - lin.min(-1)) / np.maximum(lin.max(-1), 1e-3), 0.1, 0.3)
                g[..., :3] *= (1 + (np.array([0.32, 0.75, 0.22]) / 0.35 - 1) * grey[..., None])
                tile.paste(Image.fromarray(np.clip(g, 0, 255).astype(np.uint8), "RGBA"), (0, 0), a)
            else:
                tile.paste(a, (0, 0), a)
            sheet.paste(tile, (i * 520, j * 520))
    sheet.save(OUT / "foliage_contact.png")
    print("installed", ", ".join(means), "; look at", OUT / "foliage_contact.png")
