"""Draws the ground under a forest's thickets, forest_floor.png: damp mud with dead leaves and twigs lying on it, in their own colours. It tiles."""
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

from steppe_ground import MATERIALS, lum, smoothstep, to_linear, to_srgb, unit, wrap_blur

SEED, SIZE, SS = 11, 512, 3
N = SIZE * SS
MUD, DAMP = np.array([84, 64, 45]), np.array([50, 39, 30])
# dead leaves' colours and how many of each: russet, tan, dark rotted brown, grey-brown, faded yellow, and a few still green
LEAVES = [((112, 74, 48), 5), ((128, 100, 68), 5), ((76, 56, 42), 7), ((104, 90, 74), 5), ((142, 118, 74), 2), ((82, 90, 54), 1)]
# how many leaves, how long in texels, and what share of them lie in drifts rather than loose
COUNT, LENGTH, DRIFTED = 1100, (13, 27), 0.72
TWIGS = 26


def wrapped(draw, points, colour):
    pts = np.asarray(points) * SS
    for dx in (-N, 0, N):
        for dy in (-N, 0, N):
            at = pts + (dx, dy)
            if (at.max(0) > 0).all() and (at.min(0) < N).all():
                draw.polygon([tuple(p) for p in at], fill=tuple(int(c) for c in colour))


def outline(x, y, angle, length, width, curl, side=0):
    """A pointed leaf's rim about (x, y), bent by `curl`; `side` 1 or -1 gives the half of it on that side of its rib."""
    t = np.linspace(0, 1, 12)
    half = np.sin(np.pi * t ** 0.8) * width / 2
    along, bow = (t - 0.5) * length, curl * length * (4 * t * (1 - t))
    upper, lower = np.stack([along, bow + half], 1), np.stack([along, bow - half], 1)
    rib = np.stack([along, bow], 1)
    local = np.concatenate([upper, (rib if side == 1 else lower)[::-1]]) if side != -1 else np.concatenate([rib, lower[::-1]])
    ca, sa = np.cos(angle), np.sin(angle)
    return local @ np.array([[ca, sa], [-sa, ca]]) + (x, y)


def make():
    rng = np.random.default_rng(SEED)
    shape = (SIZE, SIZE)
    dirt = unit(lum(MATERIALS / "dirt.png"))
    damp = unit(wrap_blur(rng.standard_normal(shape), 34.0))
    grit = unit(wrap_blur(rng.standard_normal(shape), 1.2))
    wet = smoothstep(-0.2, 1.0, damp)[..., None]
    ground = (MUD * (1 - wet) + DAMP * wet) * (1 + 0.09 * np.clip(dirt, -2, 2) + 0.05 * grit)[..., None]
    paint = Image.fromarray(ground.clip(0, 255).astype(np.uint8)).resize((N, N), Image.BICUBIC)
    shade = Image.new("L", (N, N), 0)
    draw, under = ImageDraw.Draw(paint), ImageDraw.Draw(shade)
    drift = unit(wrap_blur(rng.standard_normal(shape), 26.0))
    colours = [c for c, n in LEAVES for _ in range(n)]

    def lay(pieces, offset=1.6):
        # each lies on the ground and on those before it, so its shadow goes down first
        nonlocal paint, draw, shade, under
        for points, colour in pieces:
            dark = [p + (offset, offset) for p in np.asarray(points)]
            wrapped(draw, dark, (34, 26, 20))
            wrapped(draw, points, colour)

    for _ in range(TWIGS):
        x, y, a, length = rng.uniform(0, SIZE), rng.uniform(0, SIZE), rng.uniform(0, 2 * np.pi), rng.uniform(40, 110)
        way, bend, w = np.array([np.cos(a), np.sin(a)]), rng.uniform(-0.12, 0.12) * length, rng.uniform(1.6, 3.2)
        across = np.array([-way[1], way[0]])
        t = np.linspace(0, 1, 8)[:, None]
        rib = np.array([x, y]) + way * t * length + across * bend * 4 * t * (1 - t)
        lay([(np.concatenate([rib + across * w * (1 - 0.6 * t), (rib - across * w * (1 - 0.6 * t))[::-1]]), np.array([92, 70, 50]) * rng.uniform(0.75, 1.25))])
    laid = 0
    while laid < COUNT:
        x, y = rng.uniform(0, SIZE, 2)
        if drift[int(y), int(x)] < 0.1 and rng.random() < DRIFTED:
            continue
        laid += 1
        colour = np.array(colours[rng.integers(len(colours))]) * rng.uniform(0.78, 1.18)
        a, length, curl = rng.uniform(0, 2 * np.pi), rng.uniform(*LENGTH), rng.uniform(-0.12, 0.12)
        width = length * rng.uniform(0.38, 0.56)
        lay([(outline(x, y, a, length, width, curl), colour)])
        # one half in shade, and a pale rib down the middle
        wrapped(draw, outline(x, y, a, length, width, curl, side=-1), colour * 0.8)
        wrapped(draw, outline(x, y, a, length * 0.96, 1.4, curl), colour * 1.25)
    # softened across the seam too
    padded = np.pad(np.asarray(paint), ((24, 24), (24, 24), (0, 0)), mode="wrap")
    soft = np.asarray(Image.fromarray(padded).filter(ImageFilter.GaussianBlur(SS * 0.45)))[24:-24, 24:-24]
    small = np.asarray(Image.fromarray(soft).resize(shape, Image.LANCZOS), np.float64) / 255
    return small


if __name__ == "__main__":
    img = make()
    out = sys.argv[1] if len(sys.argv) > 1 else MATERIALS / "forest_floor.png"
    Image.fromarray((img * 255).round().clip(0, 255).astype(np.uint8)).save(out)
    print(f"{out} linear mean {to_linear(img).reshape(-1, 3).mean(0).round(4)}")
