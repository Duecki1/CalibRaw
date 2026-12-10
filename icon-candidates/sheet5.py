#!/usr/bin/env python3
"""Contact sheet for candidates 31-35 at platform sizes."""
import os
from PIL import Image, ImageDraw, ImageFont

OUT = os.path.dirname(os.path.abspath(__file__))
NAMES = ["31-monogram-c", "32-metal-aperture", "33-scope-wave",
         "34-glass-orb", "35-spectrum-ribbon"]
DARK = (18, 20, 24)
LIGHT = (242, 243, 245)
FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"

def font(sz):
    try:
        return ImageFont.truetype(FONT, sz)
    except OSError:
        return ImageFont.load_default()

imgs = {n: Image.open(os.path.join(OUT, n + ".png")).convert("RGBA")
        for n in NAMES}
PAD, GAP = 28, 40
SMALLS = (96, 48, 24, 12)
PANEL_W = sum(SMALLS) + GAP * (len(SMALLS) + 1)
ROW_H = 256 + 56
W_SHEET = PAD + 256 + GAP + PANEL_W + GAP + PANEL_W + PAD
H_SHEET = PAD + 60 + len(NAMES) * (ROW_H + GAP) + PAD

sheet = Image.new("RGB", (W_SHEET, H_SHEET), (24, 26, 31))
d = ImageDraw.Draw(sheet)
d.text((PAD, PAD), "CalibRaw icon candidates 31-35 — 256 px, then dark and "
       "light panels at 96 / 48 / 24 / 12 px", font=font(30),
       fill=(230, 232, 236))
y = PAD + 60
for n in NAMES:
    d.text((PAD, y), n, font=font(26), fill=(126, 170, 213))
    y += 40
    big = imgs[n].resize((256, 256), Image.LANCZOS)
    sheet.paste(big, (PAD, y), big)
    for bg in (DARK, LIGHT):
        x = PAD + 256 + GAP
        panel = Image.new("RGB", (PANEL_W, 256), bg)
        px = GAP
        for sz in SMALLS:
            sm = imgs[n].resize((sz, sz), Image.LANCZOS)
            panel.paste(sm, (px, (256 - sz) // 2), sm)
            px += sz + GAP
        sheet.paste(panel, (x, y))
        x += PANEL_W + GAP
    y += ROW_H
sheet.save(os.path.join(OUT, "preview5-platforms.png"))
for n in NAMES:
    imgs[n].resize((96, 96), Image.LANCZOS).save(
        os.path.join(OUT, f"small-{n}.png"))
print("sheet written", sheet.size)
