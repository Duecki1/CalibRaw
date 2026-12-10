#!/usr/bin/env python3
"""10 flat, simple CalibRaw icon candidates (RapidRAW-like design language):
flat solid fills, bold shapes, no gloss, no drop shadows.
Palette: bg #15171c, shape #f2f3f5, accent #4f84b9, accent bright #7eaad5.
"""
import math, os

OUT = os.path.dirname(os.path.abspath(__file__))
BG = "#15171c"
W = "#f2f3f5"      # shape white
AB = "#4f84b9"     # accent
AL = "#7eaad5"     # accent light

def polar(cx, cy, r, deg):
    a = math.radians(deg)
    return (cx + r * math.cos(a), cy + r * math.sin(a))

def pt(p):
    return f"{p[0]:.1f} {p[1]:.1f}"

def head():
    return ('<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" '
            'viewBox="0 0 1024 1024" role="img" aria-label="CalibRaw">\n'
            f'  <rect width="1024" height="1024" fill="{BG}"/>\n')

def arcpath(cx, cy, r, a1, a2):
    p1, p2 = polar(cx, cy, r, a1), polar(cx, cy, r, a2)
    large = 1 if (a2 - a1) > 180 else 0
    return f"M {pt(p1)} A {r} {r} 0 {large} 1 {pt(p2)}"

def crosshair(cx, cy, r, sw=7, tick=11):
    return f"""
    <circle cx="{cx}" cy="{cy}" r="{r}" fill="none" stroke="#ffffff" stroke-width="{sw}"/>
    <circle cx="{cx}" cy="{cy}" r="{r*0.3:.1f}" fill="#ffffff"/>
    <line x1="{cx}" y1="{cy-r-tick}" x2="{cx}" y2="{cy-r+2}" stroke="#ffffff" stroke-width="{sw}" stroke-linecap="round"/>
    <line x1="{cx}" y1="{cy+r-2}" x2="{cx}" y2="{cy+r+tick}" stroke="#ffffff" stroke-width="{sw}" stroke-linecap="round"/>
    <line x1="{cx-r-tick}" y1="{cy}" x2="{cx-r+2}" y2="{cy}" stroke="#ffffff" stroke-width="{sw}" stroke-linecap="round"/>
    <line x1="{cx+r-2}" y1="{cy}" x2="{cx+r+tick}" y2="{cy}" stroke="#ffffff" stroke-width="{sw}" stroke-linecap="round"/>
"""

# ------------------------------------------------- 06: C-shaped aperture
def icon_06():
    cx = cy = 512
    R, RI = 380.0, 172.0
    blades = []
    for k in range(5):                     # blade centered at 60..300 deg, opening at 0 (right)
        c = 60 + k * 60
        i1 = polar(cx, cy, RI, c - 30)
        i2 = polar(cx, cy, RI, c + 30)
        opts = [polar(cx, cy, R, a) for a in range(int(c - 30), int(c + 30) + 1, 3)]
        poly = " ".join(pt(p) for p in [i1] + opts + [i2])
        fill = AB if k == 2 else W          # left blade in accent
        blades.append(f'<polygon points="{poly}" fill="{fill}" stroke="{BG}" '
                      f'stroke-width="14" stroke-linejoin="round"/>')
    body = f"""
  {''.join(blades)}
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 07: color checker card, flat
def icon_07():
    cw, chh, gap = 136, 109, 28
    cardx, cardy, cardw, cardh = 232, 272, 560, 480
    mx = (cardw - (3 * cw + 2 * gap)) / 2
    my = (cardh - (3 * chh + 2 * gap)) / 2
    colors = [
        ["#735244", "#C29682", AB],
        ["#576C43", "#D67E2C", "#505BA6"],
        ["#C15A63", "#E0A32E", "#383D96"],
    ]
    chips = []
    for r in range(3):
        for c in range(3):
            x, y = mx + c * (cw + gap), my + r * (chh + gap)
            chips.append(f'<rect x="{x:.1f}" y="{y:.1f}" width="{cw}" height="{chh}" rx="20" fill="{colors[r][c]}"/>')
    ax, ay = mx + 2 * (cw + gap) + cw / 2, my + chh / 2
    body = f"""
  <rect x="{cardx}" y="{cardy}" width="{cardw}" height="{cardh}" rx="56" fill="#f4f2ed"/>
  <g transform="translate({cardx} {cardy})">
    {''.join(chips)}
  </g>
  {crosshair(ax + cardx, ay + cardy, 34)}
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 08: RAW split (grey | color landscape)
def scene(prefix, sky, sun, m1, m2, x0, y0, x1, y1):
    return f"""
    <clipPath id="{prefix}"><rect x="{x0}" y="{y0}" width="{x1-x0}" height="{y1-y0}" rx="88"/></clipPath>
    <g clip-path="url(#{prefix})">
      <rect x="{x0}" y="{y0}" width="{x1-x0}" height="{y1-y0}" fill="{sky}"/>
      <circle cx="620" cy="420" r="92" fill="{sun}"/>
      <polygon points="232,792 470,470 700,792" fill="{m1}"/>
      <polygon points="500,792 690,560 880,792" fill="{m2}"/>
    </g>
"""

def icon_08():
    body = f"""
  <defs>
    <clipPath id="fr"><rect x="232" y="232" width="560" height="560" rx="88"/></clipPath>
    <clipPath id="left"><polygon points="232,232 570,232 440,792 232,792"/></clipPath>
    <clipPath id="right"><polygon points="570,232 792,232 792,792 440,792"/></clipPath>
  </defs>
  <g clip-path="url(#fr)">
    <g clip-path="url(#left)">
      <rect x="232" y="232" width="560" height="560" fill="#a7adb5"/>
      <circle cx="620" cy="420" r="92" fill="#dfe3e7"/>
      <polygon points="232,792 470,470 700,792" fill="#52575f"/>
      <polygon points="500,792 690,560 880,792" fill="#3f444b"/>
    </g>
    <g clip-path="url(#right)">
      <rect x="232" y="232" width="560" height="560" fill="#f2a13c"/>
      <circle cx="620" cy="420" r="92" fill="#ffd94d"/>
      <polygon points="232,792 470,470 700,792" fill="#2e6e63"/>
      <polygon points="500,792 690,560 880,792" fill="#1f4e57"/>
    </g>
    <line x1="570" y1="232" x2="440" y2="792" stroke="{BG}" stroke-width="10"/>
  </g>
  <rect x="232" y="232" width="560" height="560" rx="88" fill="none" stroke="{W}" stroke-width="22"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 09: flat histogram bars
def icon_09():
    hs = [200, 320, 480, 560, 400, 250]
    bw, gap, base = 80, 38, 740
    x0 = 512 - (6 * bw + 5 * gap) / 2
    bars = []
    for i, h in enumerate(hs):
        x = x0 + i * (bw + gap)
        col = AB if h == max(hs) else W
        bars.append(f'<rect x="{x:.1f}" y="{base-h}" width="{bw}" height="{h}" rx="24" fill="{col}"/>')
    body = f"""
  <line x1="{x0-30:.1f}" y1="{base+26}" x2="{x0+6*bw+5*gap+30:.1f}" y2="{base+26}" stroke="#3a4048" stroke-width="10" stroke-linecap="round"/>
  {''.join(bars)}
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 10: segmented ring (C)
def icon_10():
    cx = cy = 512
    r, sw = 292, 118
    cols = [AL, AB, "#35618e", AL, W]     # arcs centered at 60..300
    arcs = []
    for k in range(5):
        c = 60 + k * 60
        d = arcpath(cx, cy, r, c - 25.5, c + 25.5)
        arcs.append(f'<path d="{d}" fill="none" stroke="{cols[k]}" stroke-width="{sw}" stroke-linecap="butt"/>')
    body = f"""
  {''.join(arcs)}
  <circle cx="512" cy="512" r="58" fill="{W}"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 11: bold C monogram
def icon_11():
    body = f"""
  <path d="{arcpath(512, 512, 298, 52, 308)}" fill="none" stroke="{W}" stroke-width="148" stroke-linecap="round"/>
  <circle cx="822" cy="512" r="62" fill="{AB}"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 12: demosaic (Bayer pixels -> image)
def icon_12():
    x0, y0, side, rx = 232, 232, 560, 88
    cell = 56
    n = side // cell  # 10
    bayer = {"R": "#e2574c", "G": "#5cb56a", "B": AB}
    cells = []
    for r in range(n):
        for c in range(n):
            key = ("R" if (r + c) % 2 == 0 else "G") if r % 2 == 0 else ("G" if (r + c) % 2 == 0 else "B")
            cells.append(f'<rect x="{x0+c*cell}" y="{y0+r*cell}" width="{cell}" height="{cell}" fill="{bayer[key]}"/>')
    # staircase boundary between mosaic and smooth gradient
    steps = [0, 0, 1, 1, 1, 2, 2, 2, 2, 3]
    bx = [470 + 55 * s for s in steps]
    stair = " ".join(pt((bx[r], y0 + cell * (r + 1))) for r in range(n))
    mosaic_clip = f"232,232 {bx[0]:.0f},232 {stair} 232,792"
    body = f"""
  <defs>
    <clipPath id="fr"><rect x="{x0}" y="{y0}" width="{side}" height="{side}" rx="{rx}"/></clipPath>
    <clipPath id="mos"><polygon points="{mosaic_clip}"/></clipPath>
    <linearGradient id="blend" x1="{x0}" y1="0" x2="{x0+side}" y2="0" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#e2574c"/>
      <stop offset="0.28" stop-color="#e8963c"/>
      <stop offset="0.55" stop-color="#5cb56a"/>
      <stop offset="0.8" stop-color="{AB}"/>
      <stop offset="1" stop-color="#7e5fc0"/>
    </linearGradient>
  </defs>
  <g clip-path="url(#fr)">
    <rect x="{x0}" y="{y0}" width="{side}" height="{side}" fill="url(#blend)"/>
    <g clip-path="url(#mos)">
      {''.join(cells)}
    </g>
  </g>
  <rect x="{x0}" y="{y0}" width="{side}" height="{side}" rx="{rx}" fill="none" stroke="{W}" stroke-width="22"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 13: adjustment slider
def icon_13():
    body = f"""
  <rect x="192" y="512" width="640" height="48" rx="24" fill="#272c34"/>
  <rect x="192" y="512" width="368" height="48" rx="24" fill="{AB}"/>
  <circle cx="560" cy="536" r="72" fill="{W}"/>
  <circle cx="560" cy="536" r="26" fill="{AB}"/>
  <circle cx="272" cy="668" r="10" fill="#3a4048"/>
  <circle cx="512" cy="668" r="10" fill="#3a4048"/>
  <circle cx="752" cy="668" r="10" fill="#3a4048"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 14: hex aperture segments
def icon_14():
    cx = cy = 512
    R, RI = 380.0, 168.0
    verts = [polar(cx, cy, R, 60 * k) for k in range(6)]
    inners = [polar(cx, cy, RI, 60 * k) for k in range(6)]
    segs = []
    for k in range(6):
        k2 = (k + 1) % 6
        poly = " ".join(pt(p) for p in [verts[k], verts[k2], inners[k2], inners[k]])
        col = AB if k == 0 else (W if k % 2 == 1 else "#c9d6e4")
        segs.append(f'<polygon points="{poly}" fill="{col}" stroke="{BG}" stroke-width="12" stroke-linejoin="round"/>')
    body = f"""
  {''.join(segs)}
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 15: floating chip grid
def icon_15():
    cw, gap = 128, 26
    cardw = 4 * cw + 3 * gap          # 590
    cardh = 3 * cw + 2 * gap          # 436
    x0, y0 = 512 - cardw / 2, 512 - cardh / 2
    colors = [
        ["#d67e2c", "#505ba6", AB, "#c15a63"],
        ["#627a9d", "#e0a32e", "#576c43", "#9dbcbc"],
        ["#735244", "#af363c", "#2e8f86", "#edeef1"],
    ]
    chips = []
    for r in range(3):
        for c in range(4):
            x, y = x0 + c * (cw + gap), y0 + r * (cw + gap)
            chips.append(f'<rect x="{x:.1f}" y="{y:.1f}" width="{cw}" height="{cw}" rx="26" fill="{colors[r][c]}"/>')
    ax, ay = x0 + 2 * (cw + gap) + cw / 2, y0 + cw / 2
    body = f"""
  <g transform="rotate(-6 512 512)">
    {''.join(chips)}
    {crosshair(ax, ay, 34)}
  </g>
"""
    return head() + body + "</svg>\n"

icons = {
    "06-c-aperture": icon_06(),
    "07-checker-card": icon_07(),
    "08-raw-split": icon_08(),
    "09-histogram": icon_09(),
    "10-ring-c": icon_10(),
    "11-c-monogram": icon_11(),
    "12-demosaic": icon_12(),
    "13-slider": icon_13(),
    "14-hex-aperture": icon_14(),
    "15-chip-grid": icon_15(),
}
for name, svg in icons.items():
    with open(os.path.join(OUT, f"{name}.svg"), "w") as f:
        f.write(svg)
print("wrote:", ", ".join(icons))