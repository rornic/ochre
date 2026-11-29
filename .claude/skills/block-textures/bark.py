#!/usr/bin/env python3
"""Paints the bark layer, not with SDXL: a net of warm dark furrows running up the trunk, parting and joining round long raised ridges,
each ridge lit down one edge and shaded down the other, laid in a few flat tones like brush strokes. Writes out/512/LogBark.png;
`python materials.py LogBark` installs it.

    python bark.py                 # the committed style
    python bark.py --style pine    # or `faint`, `fine`, `wash`: the variants, to out/bark_<style>.png
"""
import argparse

import numpy as np
from PIL import Image

from generate import OUT, PAINTED_OUT
from lora_paint import linear, srgb, wrap_blur

SIZE, SS = 512, 2
N = SIZE * SS
# sRGB: deep in a furrow, a ridge's shaded side, its face and its lit edge
FURROW, SHADE, PLATE, LIT = (0x4A, 0x34, 0x25), (0x5E, 0x46, 0x33), (0x72, 0x57, 0x40), (0x8E, 0x70, 0x52)
# the layer's mean in linear light, a little over a log's lightest bark so the facets' tones (at most 1) bring it to the log's
MEAN = np.array([0.15, 0.087, 0.047])
STYLES = {
    # cells: ridges across the layer (it covers 8 blocks); stretch: how much longer a ridge is than wide; furrow: their width, in ridges;
    # depth: how far a furrow goes from the ridge's tone to FURROW, past 1 deeper still; warp: how far the furrows wander, in ridges; lit: the lit and shaded
    # edges' strength; tones: the flat tones a ridge's strokes are laid in; across: how wide a furrow across the trunk is, as a share of one up it
    "ridged": dict(cells=30, stretch=8.0, furrow=0.24, depth=1.1, warp=0.35, lit=0.8, tones=3, across=0.15),
    # the same ridges, fewer, with shallower furrows: almost plain brown on a trunk up close
    "faint": dict(cells=24, stretch=8.0, furrow=0.17, depth=0.8, warp=0.35, lit=0.6, tones=3, across=0.15),
    # twice as many, as if the layer were tiled at half size on a trunk
    "fine": dict(cells=48, stretch=8.0, furrow=0.18, depth=0.7, warp=0.35, lit=0.5, tones=3, across=0.15),
    # broad flat plates, a little longer than wide, between narrow cracks
    "pine": dict(cells=14, stretch=2.8, furrow=0.1, depth=0.75, warp=0.4, lit=0.45, tones=3, across=0.5),
    # nearly flat: long strokes of tone, and only a shallow furrow here and there
    "wash": dict(cells=18, stretch=7.0, furrow=0.06, depth=0.35, warp=0.4, lit=0.3, tones=4, across=0.2),
}
DEFAULT = "ridged"


def noise(rng, sx, sy):
    """Smooth noise that tiles, at unit deviation, its features about sx pixels across and sy up."""
    fx, fy = np.fft.fftfreq(N)[None, :] * sx, np.fft.fftfreq(N)[:, None] * sy
    a = np.real(np.fft.ifft2(np.fft.fft2(rng.normal(size=(N, N))) * np.exp(-2 * (np.pi ** 2) * (fx ** 2 + fy ** 2))))
    return a / a.std()


def ridges(rng, cells, stretch, warp):
    """Each pixel's distance to the furrow round its ridge, in ridge widths, and which ridge it's on: a Voronoi net of ridges
    `stretch` times longer than wide, on a torus so the layer tiles, its furrows wandering by `warp` ridges."""
    width = N / cells
    rows = max(1, round(cells / stretch))
    # evenly spaced, as two near points make a blot of furrow, each column slid up its own way so ridge ends don't course like brickwork
    gx, gy = np.repeat(np.arange(cells), rows), np.tile(np.arange(rows), cells)
    slide = rng.uniform(0, 1, cells)[gx]
    points = np.stack([(gx + rng.uniform(0.3, 0.7, gx.size)) * width, (gy + slide + rng.uniform(-0.25, 0.25, gx.size)) * N / rows % N], 1)
    y, x = np.mgrid[0:N, 0:N].astype(np.float32)
    x += warp * width * noise(rng, width, width * stretch)
    y += warp * width * stretch * 0.3 * noise(rng, width, width * stretch)
    near, second, which = np.full((N, N), np.inf, np.float32), np.full((N, N), np.inf, np.float32), np.zeros((N, N), int)
    for k, (px, py) in enumerate(points):
        dx = (x - px + N / 2) % N - N / 2
        dy = ((y - py + N / 2) % N - N / 2) / stretch
        d = np.hypot(dx, dy)
        closer = d < near
        second = np.where(closer, near, np.minimum(second, d))
        which = np.where(closer, k, which)
        near = np.where(closer, d, near)
    return (second - near) / 2 / width, which, len(points)


def smoothstep(a, b, v):
    t = np.clip((v - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


def mix(a, b, t):
    return np.asarray(a, float) + (np.asarray(b, float) - np.asarray(a, float)) * t[..., None]


def paint(style, seed=3):
    s = STYLES[style]
    rng = np.random.default_rng(seed)
    width = N / s["cells"]
    edge, which, count = ridges(rng, s["cells"], s["stretch"], s["warp"])
    # a furrow's width swells and thins along it, and its edge is ragged as a dry brush leaves it
    furrow = s["furrow"] * (1 + 0.2 * noise(rng, width * 2, width * s["stretch"] * 0.7)) + 0.02 * noise(rng, 5, 24)
    # a furrow running across the trunk is only where two ridges' ends meet, so it closes to a crack
    across = np.abs(np.roll(edge, -1, 1) - np.roll(edge, 1, 1))
    up = np.abs(np.roll(edge, -1, 0) - np.roll(edge, 1, 0))
    furrow *= s["across"] + (1 - s["across"]) * across ** 2 / (across ** 2 + up ** 2 + 1e-12)
    ridge = smoothstep(0.6, 1.0, edge / np.maximum(furrow, 0.01))
    # lit down the ridge's left edge, where its furrow lies to the left, and shaded down its right
    band = width * 0.18
    slope = (np.roll(edge, -1, 1) - np.roll(edge, 1, 1)) / 2 * width
    near_edge = 1 - smoothstep(0, band / width + s["furrow"], edge)
    lit = s["lit"] * ridge * near_edge * smoothstep(0.1, 0.5, slope)
    shade = s["lit"] * ridge * near_edge * smoothstep(0.1, 0.5, -slope)
    # each ridge's face in a few flat tones: long strokes up it, quantised so they read as laid on, not airbrushed
    strokes = noise(rng, width * 0.45, width * s["stretch"] * 0.6) + 0.35 * rng.normal(0, 1, count)[which]
    tone = np.round(np.clip(strokes * 0.5 + 0.5, 0, 0.999) * s["tones"] - 0.5) / max(s["tones"] - 1, 1)
    # its darkest stroke stays well above a furrow's, so only the furrows read as dark
    face = mix(mix(SHADE, PLATE, 0.5 + np.clip(tone, 0, 0.5)), LIT, np.clip(tone - 0.5, 0, 0.5) * 0.8)
    face = mix(face, LIT, lit)
    face = mix(face, SHADE, shade * 0.8)
    deep = mix(face, FURROW, np.full((N, N), s["depth"]))
    img = mix(deep, face, ridge) / 255
    a = np.asarray(Image.fromarray((np.clip(img, 0, 1) * 255).round().astype("uint8")).resize((SIZE, SIZE), Image.LANCZOS), float) / 255
    # soften the edges a touch, as a brush loaded with paint leaves them
    a = np.stack([0.75 * a[..., c] + 0.25 * wrap_blur(a[..., c], 3) for c in range(3)], -1)
    lin = linear(np.clip(a, 0, 1))
    lin = lin * (MEAN / lin.reshape(-1, 3).mean(0))
    return Image.fromarray((np.clip(srgb(np.clip(lin, 0, 1)), 0, 1) * 255).round().astype("uint8"))


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--style", default=DEFAULT, choices=sorted(STYLES))
    ap.add_argument("--seed", type=int, default=3)
    args = ap.parse_args()
    img = paint(args.style, args.seed)
    img.save(OUT / f"bark_{args.style}.png")
    if args.style == DEFAULT:
        PAINTED_OUT.mkdir(parents=True, exist_ok=True)
        img.save(PAINTED_OUT / "LogBark.png")
    print("painted", args.style, "mean", linear(np.asarray(img, float) / 255).reshape(-1, 3).mean(0).round(4))
