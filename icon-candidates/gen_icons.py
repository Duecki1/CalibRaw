#!/usr/bin/env python3
"""Generate 5 candidate app icons for CalibRaw as SVGs (1024x1024, full-bleed square).

Brand palette (from Moduwu dark theme):
  window   #121418   panel #181A1F   border #30343C
  accent   #4F84B9   accent_bright #7EAAD5
RAW-development spectrum hues for the color story.
"""
import math, os

OUT = os.path.dirname(os.path.abspath(__file__))

def polar(cx, cy, r, deg):
    a = math.radians(deg)
    return (cx + r * math.cos(a), cy + r * math.sin(a))

def pt(p):
    return f"{p[0]:.1f},{p[1]:.1f}"

BG = """
  <defs>
    <radialGradient id="bg" cx="50%" cy="42%" r="75%">
      <stop offset="0%" stop-color="#1d212a"/>
      <stop offset="70%" stop-color="#14171d"/>
      <stop offset="100%" stop-color="#0e1014"/>
    </radialGradient>
  </defs>
  <rect width="1024" height="1024" fill="url(#bg)"/>
"""

SVG_HEAD = ('<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" '
            'viewBox="0 0 1024 1024" role="img" aria-label="CalibRaw">\n')

# ---------------------------------------------------------------- 1: Spectrum aperture
def icon_aperture():
    cx = cy = 512
    R, RI = 352.0, 150.0
    hues = [  # (inner color, outer color) per blade, brand blue first
        ("#33567d", "#7eaad5"),  # brand blue
        ("#1f6f7c", "#7fd8e4"),  # cyan
        ("#2e7a45", "#9ad97e"),  # green
        ("#8a6420", "#f5c85c"),  # yellow
        ("#8a4526", "#f09a62"),  # orange
        ("#4e3d80", "#a88fe0"),  # violet
    ]
    defs = []
    polys = []
    hexpts = []
    for k in range(6):
        a0 = k * 60 - 90
        i1 = polar(cx, cy, RI, a0 - 15)
        i2 = polar(cx, cy, RI, a0 + 45)
        o1 = polar(cx, cy, R, a0)
        o2 = polar(cx, cy, R, a0 + 60)
        c_in, c_out = hues[k]
        g = (f'<linearGradient id="bl{k}" gradientUnits="userSpaceOnUse" '
             f'x1="{(i1[0]+i2[0])/2:.1f}" y1="{(i1[1]+i2[1])/2:.1f}" '
             f'x2="{(o1[0]+o2[0])/2:.1f}" y2="{(o1[1]+o2[1])/2:.1f}">'
             f'<stop offset="0%" stop-color="{c_out}"/>'
             f'<stop offset="100%" stop-color="{c_in}"/></linearGradient>')
        defs.append(g)
        polys.append(f'<polygon points="{pt(i1)} {pt(i2)} {pt(o2)} {pt(o1)}" '
                     f'fill="url(#bl{k})" stroke="#101216" stroke-width="9" stroke-linejoin="round"/>')
        if k == 0:
            hexpts.append(i1)
        hexpts.append(i2)
    hexstr = " ".join(pt(p) for p in hexpts[:6])
    body = f"""
  <circle cx="512" cy="512" r="398" fill="#171a20"/>
  <circle cx="512" cy="512" r="398" fill="none" stroke="#262a32" stroke-width="4"/>
  {''.join(polys)}
  <defs>
    <radialGradient id="pupil" cx="46%" cy="42%" r="70%">
      <stop offset="0%" stop-color="#ffffff"/>
      <stop offset="55%" stop-color="#dbe9f7"/>
      <stop offset="100%" stop-color="#9db9d6"/>
    </radialGradient>
  </defs>
  <polygon points="{hexstr}" fill="url(#pupil)"/>
"""
    return SVG_HEAD + f"<defs>{''.join(defs)}</defs>" + BG + body + "</svg>\n"

# ---------------------------------------------------------------- 2: Calibration card
def icon_card():
    rows = [
        ["#735244", "#C29682", "#627A9D", "#576C43", "#D67E2C", "#505BA6"],
        ["#C15A63", "#5E3C6C", "#9DBCBC", "#E0A32E", "#383D96", "#469449"],
        ["#AF363C", "#E8622A", "#F2C500", "#B04A8F", "#2E8F86", "#8A8F3C"],
        ["#3A3B3E", "#6B6C72", "#9C9DA3", "#CDCED3", "#EDEEF1", "#FBFBFC"],
    ]
    # swap the sky chip for the brand accent -> the "calibrated" point
    rows[0][2] = "#4F84B9"
    gap = 16
    cw, ch = 82, 78
    # center the 6x4 grid (572 x 360) inside the 672 x 512 card
    mx, my = (672 - (6 * cw + 5 * gap)) / 2, (512 - (4 * ch + 3 * gap)) / 2
    chips = []
    for r in range(4):
        for c in range(6):
            x = mx + c * (cw + gap)
            y = my + r * (ch + gap)
            chips.append(f'<rect x="{x}" y="{y}" width="{cw}" height="{ch}" rx="10" fill="{rows[r][c]}"/>')
    # calibration marker around the accent chip (row 0, col 2)
    ax = mx + 2 * (cw + gap) + cw / 2
    ay = my + ch / 2
    marker = f"""
    <circle cx="{ax}" cy="{ay}" r="15" fill="none" stroke="#ffffff" stroke-width="7"/>
    <circle cx="{ax}" cy="{ay}" r="4.5" fill="#ffffff"/>
    <line x1="{ax}" y1="{ay-30}" x2="{ax}" y2="{ay-19}" stroke="#ffffff" stroke-width="7" stroke-linecap="round"/>
    <line x1="{ax}" y1="{ay+19}" x2="{ax}" y2="{ay+30}" stroke="#ffffff" stroke-width="7" stroke-linecap="round"/>
    <line x1="{ax-30}" y1="{ay}" x2="{ax-19}" y2="{ay}" stroke="#ffffff" stroke-width="7" stroke-linecap="round"/>
    <line x1="{ax+19}" y1="{ay}" x2="{ax+30}" y2="{ay}" stroke="#ffffff" stroke-width="7" stroke-linecap="round"/>
"""
    body = f"""
  <defs>
    <filter id="sh" x="-30%" y="-30%" width="160%" height="160%">
      <feDropShadow dx="0" dy="18" stdDeviation="26" flood-color="#000000" flood-opacity="0.55"/>
    </filter>
  </defs>
  <g transform="rotate(-7 512 512)" filter="url(#sh)">
    <rect x="176" y="256" width="672" height="512" rx="44" fill="#f2efe9"/>
    <g transform="translate(176 256)">
      {''.join(chips)}
      {marker}
    </g>
  </g>
"""
    return SVG_HEAD + BG + body + "</svg>\n"

# ---------------------------------------------------------------- 3: Lens with tone curve
def icon_lens():
    body = f"""
  <defs>
    <radialGradient id="glass" cx="42%" cy="38%" r="75%">
      <stop offset="0%" stop-color="#2a527e"/>
      <stop offset="45%" stop-color="#16324f"/>
      <stop offset="100%" stop-color="#0a1622"/>
    </radialGradient>
    <linearGradient id="fill" x1="0" y1="1" x2="0" y2="0">
      <stop offset="0%" stop-color="#4f84b9" stop-opacity="0"/>
      <stop offset="100%" stop-color="#7eaad5" stop-opacity="0.55"/>
    </linearGradient>
    <clipPath id="gc"><circle cx="512" cy="512" r="238"/></clipPath>
  </defs>
  <circle cx="512" cy="512" r="396" fill="#191c22" stroke="#2e323b" stroke-width="5"/>
  <circle cx="512" cy="512" r="358" fill="none" stroke="#242830" stroke-width="34" stroke-dasharray="10 13"/>
  <circle cx="512" cy="512" r="308" fill="#13161b" stroke="#30343c" stroke-width="4"/>
  <circle cx="512" cy="512" r="238" fill="url(#glass)"/>
  <g clip-path="url(#gc)">
    <line x1="274" y1="512" x2="750" y2="512" stroke="#3d5a7d" stroke-width="2" opacity="0.6"/>
    <line x1="512" y1="274" x2="512" y2="750" stroke="#3d5a7d" stroke-width="2" opacity="0.6"/>
    <path d="M 300 690 C 430 690 462 588 512 512 C 562 436 596 338 716 338 L 770 338 L 770 770 L 300 770 Z"
          fill="url(#fill)"/>
    <path d="M 310 690 C 430 690 462 588 512 512 C 562 436 596 338 716 338"
          fill="none" stroke="#ffffff" stroke-width="13" stroke-linecap="round"/>
    <ellipse cx="428" cy="392" rx="120" ry="58" fill="#ffffff" opacity="0.14"
             transform="rotate(-32 428 392)"/>
  </g>
  <circle cx="512" cy="512" r="238" fill="none" stroke="#4f84b9" stroke-width="4" opacity="0.65"/>
  <circle cx="512" cy="512" r="252" fill="none" stroke="#0c0e12" stroke-width="6"/>
"""
    return SVG_HEAD + BG + body + "</svg>\n"

# ---------------------------------------------------------------- 4: Prism dispersion
def icon_prism():
    beams = []
    angles = [-20, -12, -4, 4, 12, 20]
    cols = ["#ff5a4e", "#ff9d3b", "#ffd23b", "#5fd06a", "#4ec9d9", "#8f7ae0"]
    ox, oy = 622, 520
    for a, col in zip(angles, cols):
        ex, ey = polar(ox, oy, 345, a)
        beams.append(f'<line x1="{ox}" y1="{oy}" x2="{ex:.1f}" y2="{ey:.1f}" '
                     f'stroke="{col}" stroke-width="16" stroke-linecap="round" opacity="0.28"/>')
        beams.append(f'<line x1="{ox}" y1="{oy}" x2="{ex:.1f}" y2="{ey:.1f}" '
                     f'stroke="{col}" stroke-width="9" stroke-linecap="round"/>')
    body = f"""
  <defs>
    <linearGradient id="prism" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#2c3240"/>
      <stop offset="100%" stop-color="#1a1e26"/>
    </linearGradient>
  </defs>
  {''.join(beams)}
  <line x1="96" y1="520" x2="400" y2="520" stroke="#ffffff" stroke-width="26" opacity="0.22" stroke-linecap="round"/>
  <line x1="96" y1="520" x2="400" y2="520" stroke="#ffffff" stroke-width="14" stroke-linecap="round"/>
  <polygon points="512,282 318,650 706,650" fill="url(#prism)"
           stroke="#4a5160" stroke-width="22" stroke-linejoin="round"/>
  <line x1="512" y1="296" x2="336" y2="632" stroke="#8a93a6" stroke-width="5" opacity="0.55" stroke-linecap="round"/>
  <circle cx="398" cy="520" r="11" fill="#ffffff" opacity="0.95"/>
"""
    return SVG_HEAD + BG + body + "</svg>\n"

# ---------------------------------------------------------------- 5: Calibration reticle
def icon_reticle():
    ticks = []
    for deg in range(0, 360, 15):
        major = deg % 90 == 0
        r1 = 296 if major else 316
        r2 = 348
        w = 8 if major else 5
        col = "#7eaad5" if major else "#454c58"
        x1, y1 = polar(512, 512, r1, deg)
        x2, y2 = polar(512, 512, r2, deg)
        ticks.append(f'<line x1="{x1:.1f}" y1="{y1:.1f}" x2="{x2:.1f}" y2="{y2:.1f}" '
                     f'stroke="{col}" stroke-width="{w}" stroke-linecap="round"/>')
    body = f"""
  <defs>
    <linearGradient id="curve" x1="0" y1="1" x2="1" y2="0">
      <stop offset="0%" stop-color="#4f84b9"/>
      <stop offset="100%" stop-color="#7eaad5"/>
    </linearGradient>
    <linearGradient id="fillg" x1="0" y1="1" x2="0" y2="0">
      <stop offset="0%" stop-color="#4f84b9" stop-opacity="0"/>
      <stop offset="100%" stop-color="#4f84b9" stop-opacity="0.4"/>
    </linearGradient>
    <clipPath id="gc"><circle cx="512" cy="512" r="292"/></clipPath>
  </defs>
  <defs>
    <radialGradient id="glow" cx="50%" cy="50%" r="50%">
      <stop offset="0%" stop-color="#4f84b9" stop-opacity="0.28"/>
      <stop offset="60%" stop-color="#4f84b9" stop-opacity="0.10"/>
      <stop offset="100%" stop-color="#4f84b9" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <circle cx="512" cy="512" r="360" fill="#171a20"/>
  <circle cx="512" cy="512" r="330" fill="url(#glow)"/>
  <circle cx="512" cy="512" r="360" fill="none" stroke="#3a4048" stroke-width="5"/>
  {''.join(ticks)}
  <circle cx="512" cy="512" r="292" fill="none" stroke="#30343c" stroke-width="5"/>
  <g clip-path="url(#gc)">
    <line x1="220" y1="512" x2="804" y2="512" stroke="#262a32" stroke-width="4" stroke-dasharray="4 14"/>
    <line x1="512" y1="220" x2="512" y2="804" stroke="#262a32" stroke-width="4" stroke-dasharray="4 14"/>
    <path d="M 280 700 C 420 700 462 580 512 512 C 562 444 610 330 748 330 L 748 820 L 280 820 Z"
          fill="url(#fillg)"/>
    <path d="M 280 700 C 420 700 462 580 512 512 C 562 444 610 330 748 330"
          fill="none" stroke="url(#curve)" stroke-width="17" stroke-linecap="round"/>
  </g>
  <circle cx="512" cy="512" r="26" fill="none" stroke="#7eaad5" stroke-width="9"/>
  <circle cx="512" cy="512" r="7" fill="#7eaad5"/>
"""
    return SVG_HEAD + BG + body + "</svg>\n"

icons = {
    "1-spectrum-aperture": icon_aperture(),
    "2-calibration-card": icon_card(),
    "3-lens-curve": icon_lens(),
    "4-prism-dispersion": icon_prism(),
    "5-calibration-reticle": icon_reticle(),
}
for name, svg in icons.items():
    with open(os.path.join(OUT, f"{name}.svg"), "w") as f:
        f.write(svg)
print("wrote:", ", ".join(icons))