#!/usr/bin/env python3
"""Paints the bark layer as brush strokes, not with SDXL: long plates of warm brown between dark furrows, each plate a dab lit
on one edge, so a trunk's facets each show a stroke or two of it. Writes out/512/LogBark.png; `python materials.py LogBark` installs it.

    python bark.py                 # the committed style
    python bark.py --style soft    # or `lichen`: the variants, to out/bark_<style>.png
"""
import argparse

import numpy as np
from PIL import Image, ImageDraw

from generate import OUT, PAINTED_OUT
from lora_paint import linear, srgb, wrap_blur

SIZE, SS = 512, 2
N = SIZE * SS
# sRGB: the furrows, the bark between, its plates, their lit edges, and a cool grey the weather leaves on the oldest
FURROW, BASE, PLATE, LIT, WEATHERED = (0x2E, 0x21, 0x19), (0x5A, 0x41, 0x30), (0x74, 0x58, 0x40), (0x94, 0x76, 0x56), (0x86, 0x7E, 0x70)
LICHEN = (0x8E, 0x96, 0x6A)
# the layer's mean in linear light, a little over a log's lightest bark so the facets' tones (at most 1) bring it to the log's
MEAN = np.array([0.15, 0.087, 0.047])
STYLES = {
    # plates long and wide, few, strongly lit
    "plates": dict(plates=700, length=(70, 200), width=(11, 26), lit=0.7, vary=0.2, furrows=0.7, lichen=0),
    # more, narrower strokes, gentler light
    "soft": dict(plates=900, length=(50, 140), width=(9, 20), lit=0.35, vary=0.12, furrows=0.5, lichen=0),
    "lichen": dict(plates=700, length=(70, 200), width=(11, 26), lit=0.7, vary=0.2, furrows=0.7, lichen=60),
}


def stroke(draw, rng, x, y, length, width, colour):
    """A tapered stroke down from (x, y), wandering a little, drawn at each wrap so the layer tiles."""
    steps = 8
    t = np.linspace(0, 1, steps)
    sway = np.cumsum(rng.normal(0, width * 0.12, steps))
    xs = x + sway + np.sin(t * np.pi * rng.uniform(0.5, 1.5)) * width * 0.4
    ys = y + t * length
    half = width / 2 * np.sin(np.clip(t, 0.06, 0.94) * np.pi) ** 0.6
    outline = list(zip(xs - half, ys)) + list(zip(xs + half, ys))[::-1]
    for dx in (-N, 0, N):
        for dy in (-N, 0, N):
            draw.polygon([(px + dx, py + dy) for px, py in outline], fill=colour)


def jitter(rng, c, amount):
    k = 1 + amount * rng.uniform(-1, 1)
    return tuple(int(np.clip(v * k * (1 + 0.3 * amount * rng.uniform(-1, 1)), 0, 255)) for v in c)


def mix(a, b, t):
    return tuple(x + (y - x) * t for x, y in zip(a, b))


def paint(style, seed=3):
    s = STYLES[style]
    rng = np.random.default_rng(seed)
    img = Image.new("RGB", (N, N), FURROW)
    draw = ImageDraw.Draw(img)
    # the bark under the plates, in broad strokes, so the furrows are only where they part
    for _ in range(s["plates"] // 2):
        x, y = rng.uniform(0, N, 2)
        stroke(draw, rng, x, y, rng.uniform(*s["length"]) * SS * 1.4, rng.uniform(*s["width"]) * SS * 1.3, jitter(rng, BASE, 0.15))
    for _ in range(s["plates"]):
        x, y = rng.uniform(0, N, 2)
        length, width = rng.uniform(*s["length"]) * SS, rng.uniform(*s["width"]) * SS
        plate = jitter(rng, mix(PLATE, WEATHERED, rng.uniform(0, 0.4) ** 2), s["vary"])
        stroke(draw, rng, x, y, length, width, plate)
        # its lit edge: a narrower stroke along its left
        if rng.random() < s["lit"]:
            stroke(draw, rng, x - width * 0.22, y + length * 0.1, length * 0.7, width * 0.35, jitter(rng, mix(plate, LIT, 0.7), 0.1))
        # and a thin furrow down its right, where it parts from the next
        if rng.random() < s["furrows"]:
            stroke(draw, rng, x + width * 0.45, y + length * 0.2, length * 0.6, width * 0.16, jitter(rng, FURROW, 0.15))
    for _ in range(s["lichen"]):
        x, y = rng.uniform(0, N, 2)
        stroke(draw, rng, x, y, rng.uniform(8, 22) * SS, rng.uniform(6, 14) * SS, jitter(rng, LICHEN, 0.15))
    a = np.asarray(img.resize((SIZE, SIZE), Image.LANCZOS), float) / 255
    # soften the edges a touch, as a brush loaded with paint leaves them
    a = np.stack([0.7 * a[..., c] + 0.3 * wrap_blur(a[..., c], 3) for c in range(3)], -1)
    lin = linear(np.clip(a, 0, 1))
    lin = lin * (MEAN / lin.reshape(-1, 3).mean(0))
    return Image.fromarray((np.clip(srgb(np.clip(lin, 0, 1)), 0, 1) * 255).round().astype("uint8"))


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--style", default="plates", choices=sorted(STYLES))
    ap.add_argument("--seed", type=int, default=3)
    args = ap.parse_args()
    img = paint(args.style, args.seed)
    img.save(OUT / f"bark_{args.style}.png")
    if args.style == "plates":
        PAINTED_OUT.mkdir(parents=True, exist_ok=True)
        img.save(PAINTED_OUT / "LogBark.png")
    print("painted", args.style, "mean", linear(np.asarray(img, float) / 255).reshape(-1, 3).mean(0).round(4))
