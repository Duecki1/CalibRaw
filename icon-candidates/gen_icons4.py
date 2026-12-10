#!/usr/bin/env python3
"""CalibRaw icon candidates 26-35, high-craft rebuild.

Design language distilled from RapidRAW / Finamp / Immich / Findroid /
Home Assistant / Jellyfin / Gyroflow:
  - near-black navy tiles (#0b0e14) or one flat saturated tile
  - precise annular-sector aperture blades with spiral shear + uniform gaps
  - variable-width tapered ribbons built from sampled beziers
  - two-stop gradients, no gloss, no drop shadows
  - marks occupy ~75% of the tile, optically centred
"""
import math, os

OUT = os.path.dirname(os.path.abspath(__file__))
NAVY = "#0b0e14"
W1 = "#f2f3f5"   # shape white
W2 = "#dce1e7"   # secondary white tone
AB = "#4f84b9"
AL = "#7eaad5"
CY = "#59d0e8"
VI = "#8b7ad8"

def polar(cx, cy, r, deg):
    a = math.radians(deg)
    return (cx + r * math.cos(a), cy + r * math.sin(a))

def pt(p):
    return f"{p[0]:.1f} {p[1]:.1f}"

def head(bg=NAVY):
    return ('<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" '
            'viewBox="0 0 1024 1024" role="img" aria-label="CalibRaw">\n'
            f'  <rect width="1024" height="1024" fill="{bg}"/>\n')

def bez(p0, p1, p2, p3, t):
    u = 1 - t
    x = u**3*p0[0] + 3*u*u*t*p1[0] + 3*u*t*t*p2[0] + t**3*p3[0]
    y = u**3*p0[1] + 3*u*u*t*p1[1] + 3*u*t*t*p2[1] + t**3*p3[1]
    dx = 3*u*u*(p1[0]-p0[0]) + 6*u*t*(p2[0]-p1[0]) + 3*t*t*(p3[0]-p2[0])
    dy = 3*u*u*(p1[1]-p0[1]) + 6*u*t*(p2[1]-p1[1]) + 3*t*t*(p3[1]-p2[1])
    return (x, y), (dx, dy)

# ------------------------------------------------- 26: aperture C (RapidRAW-like)
def icon_26():
    cx = cy = 512
    R, RI = 380.0, 152.0
    blades = []
    for k in range(6):
        a1, a2 = k * 60 + 2.5, (k + 1) * 60 - 2.5
        s = 16  # spiral shear of the inner edge
        o1, o2 = polar(cx, cy, R, a1), polar(cx, cy, R, a2)
        i1, i2 = polar(cx, cy, RI, a1 + s), polar(cx, cy, RI, a2 + s)
        d = (f"M {pt(o1)} A {R} {R} 0 0 1 {pt(o2)} L {pt(i2)} "
             f"A {RI} {RI} 0 0 0 {pt(i1)} Z")
        fill = AB if k == 4 else (W1 if k % 2 == 0 else W2)
        blades.append(f'<path d="{d}" fill="{fill}" stroke="{fill}" '
                      f'stroke-width="14" stroke-linejoin="round"/>')
    body = f"""
  {''.join(blades)}
  <circle cx="512" cy="512" r="44" fill="{W1}"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 27: tapered S-ribbon (tone curve)
def icon_27():
    # single cubic with flat tails and a sharp middle -> a real sigmoid tone curve
    p0, p1, p2, p3 = (196, 724), (430, 780), (594, 244), (828, 300)
    n = 48
    left, right = [], []
    for i in range(n + 1):
        t = i / n
        (x, y), (dx, dy) = bez(p0, p1, p2, p3, t)
        ln = math.hypot(dx, dy) or 1
        nx, ny = -dy / ln, dx / ln
        w = 44 + 96 * math.sin(math.pi * t) ** 0.9
        left.append((x + nx * w / 2, y + ny * w / 2))
        right.append((x - nx * w / 2, y - ny * w / 2))
    poly = " ".join(pt(p) for p in left + right[::-1])
    body = f"""
  <defs>
    <linearGradient id="rb" x1="0" y1="1" x2="1" y2="0">
      <stop offset="0" stop-color="{AB}"/>
      <stop offset="0.6" stop-color="#5ea9e8"/>
      <stop offset="1" stop-color="{CY}"/>
    </linearGradient>
  </defs>
  <polygon points="{poly}" fill="url(#rb)" stroke="url(#rb)" stroke-width="44"
           stroke-linejoin="round"/>
  <circle cx="512" cy="512" r="30" fill="{NAVY}" stroke="{W1}" stroke-width="14"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 28: pinwheel (Immich-like)
def icon_28():
    cx = cy = 512
    R, RI = 360.0, 104.0
    cols = [("#f6c445", "#e8930c"), ("#f07a5a", "#d94f35"), ("#d65db1", "#a93e93"),
            ("#8fa7f0", "#5f7ad8"), ("#6fd8e8", "#38a8c8"), ("#6fd08f", "#3da565")]
    defs, petals = [], []
    for k, (c0, c1) in enumerate(cols):
        a1, a2 = k * 60 + 4, (k + 1) * 60 - 4
        m = (a1 + a2) / 2
        g0, g1 = polar(cx, cy, R, m), polar(cx, cy, RI, m)
        defs.append(f'<linearGradient id="p{k}" gradientUnits="userSpaceOnUse" '
                    f'x1="{g0[0]:.1f}" y1="{g0[1]:.1f}" x2="{g1[0]:.1f}" y2="{g1[1]:.1f}">'
                    f'<stop offset="0" stop-color="{c0}"/><stop offset="1" stop-color="{c1}"/></linearGradient>')
        o1, o2 = polar(cx, cy, R, a1), polar(cx, cy, R, a2)
        i1, i2 = polar(cx, cy, RI, a1), polar(cx, cy, RI, a2)
        d = (f"M {pt(o1)} A {R} {R} 0 0 1 {pt(o2)} L {pt(i2)} "
             f"A {RI} {RI} 0 0 0 {pt(i1)} Z")
        petals.append(f'<path d="{d}" fill="url(#p{k})" stroke="url(#p{k})" '
                      f'stroke-width="22" stroke-linejoin="round"/>')
    body = f"""
  <defs>{''.join(defs)}</defs>
  {''.join(petals)}
  <circle cx="512" cy="512" r="60" fill="{NAVY}"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 29: flat tile + target (HA-like)
def icon_29():
    body = f"""
  <defs>
    <linearGradient id="tile" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#66a3d8"/>
      <stop offset="1" stop-color="#3c6ba6"/>
    </linearGradient>
  </defs>
  <rect width="1024" height="1024" fill="url(#tile)"/>
  <circle cx="512" cy="512" r="176" fill="none" stroke="{W1}" stroke-width="52"/>
  <circle cx="512" cy="512" r="52" fill="{W1}"/>
  <line x1="512" y1="236" x2="512" y2="300" stroke="{W1}" stroke-width="52" stroke-linecap="round"/>
  <line x1="512" y1="724" x2="512" y2="788" stroke="{W1}" stroke-width="52" stroke-linecap="round"/>
  <line x1="236" y1="512" x2="300" y2="512" stroke="{W1}" stroke-width="52" stroke-linecap="round"/>
  <line x1="724" y1="512" x2="788" y2="512" stroke="{W1}" stroke-width="52" stroke-linecap="round"/>
"""
    return ('<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" '
            'viewBox="0 0 1024 1024" role="img" aria-label="CalibRaw">\n' + body + "</svg>\n")

# ------------------------------------------------- 30: jellyfin-like fins
def icon_30():
    # three flowing waves, phase-shifted -> colour-grading flow, not wifi
    waves = [
        ("M 176 372 C 300 300 400 444 512 372 C 624 300 724 444 848 372", CY, AB),
        ("M 176 528 C 300 456 400 600 512 528 C 624 456 724 600 848 528", AL, "#5f7ad8"),
        ("M 176 684 C 300 612 400 756 512 684 C 624 612 724 756 848 684", "#b39ae8", VI),
    ]
    defs, paths = [], []
    for i, (d, c0, c1) in enumerate(waves):
        defs.append(f'<linearGradient id="w{i}" x1="0" y1="0" x2="1" y2="0">'
                    f'<stop offset="0" stop-color="{c0}"/><stop offset="1" stop-color="{c1}"/></linearGradient>')
        paths.append(f'<path d="{d}" fill="none" stroke="url(#w{i})" stroke-width="68" stroke-linecap="round"/>')
    body = f"""
  <defs>{''.join(defs)}</defs>
  {''.join(paths)}
"""
    return head() + body + "</svg>\n"

def _arc(cx, cy, r, a1, a2):
    p1, p2 = polar(cx, cy, r, a1), polar(cx, cy, r, a2)
    large = 1 if (a2 - a1) > 180 else 0
    return f"M {pt(p1)} A {r} {r} 0 {large} 1 {pt(p2)}"

# ------------------------------------------------- 31: monoline gyro (Gyroflow-like)
def icon_31():
    body = f"""
  <defs>
    <linearGradient id="gy" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="{AL}"/>
      <stop offset="1" stop-color="{CY}"/>
    </linearGradient>
  </defs>
  <g fill="none" stroke-width="26">
    <ellipse cx="512" cy="512" rx="316" ry="126" stroke="{W1}" transform="rotate(0 512 512)"/>
    <ellipse cx="512" cy="512" rx="316" ry="126" stroke="url(#gy)" transform="rotate(60 512 512)"/>
    <ellipse cx="512" cy="512" rx="316" ry="126" stroke="{W1}" transform="rotate(120 512 512)"/>
  </g>
  <circle cx="512" cy="512" r="42" fill="{W1}"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 32: checker card (refined favourite)
def icon_32():
    cw, ch, gap = 138, 118, 26
    cardx, cardy, cardw, cardh = 246, 258, 532, 508
    mx, my = (cardw - (3 * cw + 2 * gap)) / 2, (cardh - (3 * ch + 2 * gap)) / 2
    colors = [
        ["#735244", "#c29682", AB],
        ["#576c43", "#d67e2c", "#505ba6"],
        ["#c15a63", "#e0a32e", "#383d96"],
    ]
    chips = []
    for r in range(3):
        for c in range(3):
            x, y = mx + c * (cw + gap), my + r * (ch + gap)
            chips.append(f'<rect x="{x:.1f}" y="{y:.1f}" width="{cw}" height="{ch}" rx="18" fill="{colors[r][c]}"/>')
    ax, ay = mx + 2 * (cw + gap) + cw / 2, my + ch / 2
    body = f"""
  <g transform="rotate(-5 512 512)">
    <rect x="{cardx}" y="{cardy}" width="{cardw}" height="{cardh}" rx="48" fill="#f4f2ed"/>
    <g transform="translate({cardx} {cardy})">{''.join(chips)}</g>
    <circle cx="{ax + cardx}" cy="{ay + cardy}" r="34" fill="none" stroke="#ffffff" stroke-width="8"/>
    <circle cx="{ax + cardx}" cy="{ay + cardy}" r="10" fill="#ffffff"/>
    <line x1="{ax + cardx}" y1="{ay + cardy - 52}" x2="{ax + cardx}" y2="{ay + cardy - 40}" stroke="#ffffff" stroke-width="8" stroke-linecap="round"/>
    <line x1="{ax + cardx}" y1="{ay + cardy + 40}" x2="{ax + cardx}" y2="{ay + cardy + 52}" stroke="#ffffff" stroke-width="8" stroke-linecap="round"/>
    <line x1="{ax + cardx - 52}" y1="{ay + cardy}" x2="{ax + cardx - 40}" y2="{ay + cardy}" stroke="#ffffff" stroke-width="8" stroke-linecap="round"/>
    <line x1="{ax + cardx + 40}" y1="{ay + cardy}" x2="{ax + cardx + 52}" y2="{ay + cardy}" stroke="#ffffff" stroke-width="8" stroke-linecap="round"/>
  </g>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 33: flat lens
def icon_33():
    body = f"""
  <defs>
    <linearGradient id="gl" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#5ea9e8"/>
      <stop offset="1" stop-color="#274f7d"/>
    </linearGradient>
  </defs>
  <circle cx="512" cy="512" r="368" fill="none" stroke="{W1}" stroke-width="30"/>
  <circle cx="512" cy="512" r="290" fill="none" stroke="{AB}" stroke-width="30"/>
  <circle cx="512" cy="512" r="212" fill="url(#gl)"/>
  <path d="M 356 640 C 452 640 476 560 512 512 C 548 464 574 388 668 388"
        fill="none" stroke="{W1}" stroke-width="24" stroke-linecap="round"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 34: demosaic staircase
def icon_34():
    x0, y0, side, rx = 216, 216, 592, 96
    cell = 74
    n = side // cell  # 8
    bayer = {"R": "#e2574c", "G": "#5cb56a", "B": AB}
    cells = []
    for r in range(n):
        for c in range(n):
            key = ("R" if (r + c) % 2 == 0 else "G") if r % 2 == 0 else ("G" if (r + c) % 2 == 0 else "B")
            cells.append(f'<rect x="{x0+c*cell}" y="{y0+r*cell}" width="{cell}" height="{cell}" fill="{bayer[key]}"/>')
    steps = [0, 0, 1, 1, 1, 2, 2, 2]
    bx = [430 + 90 * s for s in steps]
    stair = " ".join(pt((bx[r], y0 + cell * (r + 1))) for r in range(n))
    mosaic_clip = f"{x0},{y0} {bx[0]},{y0} {stair} {x0},{y0+side}"
    body = f"""
  <defs>
    <clipPath id="fr"><rect x="{x0}" y="{y0}" width="{side}" height="{side}" rx="{rx}"/></clipPath>
    <clipPath id="mos"><polygon points="{mosaic_clip}"/></clipPath>
    <linearGradient id="bl" x1="{x0}" y1="0" x2="{x0+side}" y2="0" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#3e7bc4"/>
      <stop offset="0.5" stop-color="{CY}"/>
      <stop offset="1" stop-color="#8b7ad8"/>
    </linearGradient>
  </defs>
  <g clip-path="url(#fr)">
    <rect x="{x0}" y="{y0}" width="{side}" height="{side}" fill="url(#bl)"/>
    <g clip-path="url(#mos)">{''.join(cells)}</g>
  </g>
  <rect x="{x0}" y="{y0}" width="{side}" height="{side}" rx="{rx}" fill="none" stroke="{W1}" stroke-width="24"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 35: segmented C ring
def icon_35():
    cx = cy = 512
    R, RI = 366.0, 178.0
    segs = []
    tones = [W1, W2, W1, AB, W1]
    for k in range(5):
        a1, a2 = 40 + k * 60 + 3, 40 + (k + 1) * 60 - 3
        o1, o2 = polar(cx, cy, R, a1), polar(cx, cy, R, a2)
        i1, i2 = polar(cx, cy, RI, a1), polar(cx, cy, RI, a2)
        d = (f"M {pt(o1)} A {R} {R} 0 0 1 {pt(o2)} L {pt(i2)} "
             f"A {RI} {RI} 0 0 0 {pt(i1)} Z")
        segs.append(f'<path d="{d}" fill="{tones[k]}" stroke="{tones[k]}" '
                    f'stroke-width="16" stroke-linejoin="round"/>')
    body = f"""
  {''.join(segs)}
  <circle cx="512" cy="512" r="52" fill="{AB}"/>
"""
    return head() + body + "</svg>\n"

icons = {
    "26-aperture-c": icon_26(),
    "27-curve-ribbon": icon_27(),
    "28-pinwheel": icon_28(),
    "29-target-tile": icon_29(),
    "30-fins": icon_30(),
    "31-gyro": icon_31(),
    "32-checker-card": icon_32(),
    "33-flat-lens": icon_33(),
    "34-demosaic": icon_34(),
    "35-segmented-c": icon_35(),
}
for name, svg in icons.items():
    with open(os.path.join(OUT, f"{name}.svg"), "w") as f:
        f.write(svg)
print("wrote:", ", ".join(icons))