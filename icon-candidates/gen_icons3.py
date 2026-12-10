#!/usr/bin/env python3
"""CalibRaw icon candidates 16-25 in the RapidRAW/Gyroflow/Findroid/Finamp/
Immich/Home Assistant/Jellyfin language: dark navy tiles, big simple marks,
smooth two-colour gradients, organic rounded shapes, white pictograms.

Palette: navy bg #0d1420, accent #4f84b9, light #7eaad5, cyan #59d0e8,
violet #8b7ad8, shape white #f2f3f5.
"""
import math, os

OUT = os.path.dirname(os.path.abspath(__file__))
NAVY = "#0d1420"
W = "#f2f3f5"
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

def arcpath(cx, cy, r, a1, a2):
    p1, p2 = polar(cx, cy, r, a1), polar(cx, cy, r, a2)
    large = 1 if (a2 - a1) > 180 else 0
    return f"M {pt(p1)} A {r} {r} 0 {large} 1 {pt(p2)}"

def arcpts(cx, cy, r, a1, a2, step=3):
    return [polar(cx, cy, r, a) for a in range(int(a1), int(a2) + 1, step)]

# ------------------------------------------------- 16: fluid C (Finamp-like)
def icon_16():
    body = f"""
  <defs>
    <linearGradient id="c" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#3e7bc4"/>
      <stop offset="0.55" stop-color="{AB}"/>
      <stop offset="1" stop-color="{CY}"/>
    </linearGradient>
    <linearGradient id="v" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#9b8ae0"/>
      <stop offset="1" stop-color="#6f5cc8"/>
    </linearGradient>
  </defs>
  <path d="{arcpath(492, 512, 296, 42, 318)}" fill="none" stroke="url(#c)"
        stroke-width="150" stroke-linecap="round"/>
  <polygon points="700,432 788,586 612,586" fill="url(#v)"
           stroke="url(#v)" stroke-width="70" stroke-linejoin="round"
           transform="rotate(18 700 540)"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 17: petal pinwheel (Immich-like)
def icon_17():
    cols = [("#3e7bc4", "#5ea9e8"), ("#4f9fd8", CY), ("#4fc4d8", "#7ee8d8"),
            ("#6f8fe0", "#9ab2f0"), ("#8b7ad8", "#b39ae8"), ("#4f84b9", AL)]
    petals = []
    for k in range(6):
        a1, a2 = k * 60 + 5, (k + 1) * 60 - 5
        c0, c1 = cols[k]
        A, B = polar(512, 512, 352, a1), polar(512, 512, 352, a2)
        T = polar(512, 512, 66, a1 - 12)
        ctrlA = polar(512, 512, 210, a1 - 26)
        ctrlB = polar(512, 512, 210, a2 + 26)
        outer = " L ".join(pt(p) for p in arcpts(512, 512, 352, a1, a2))
        petals.append(
            f'<path d="M {pt(T)} Q {pt(ctrlA)} {pt(A)} L {outer} '
            f'Q {pt(ctrlB)} {pt(T)} Z" fill="url(#pg{k})"/>')
    defs = []
    for k, (c0, c1) in enumerate(cols):
        defs.append(f'<linearGradient id="pg{k}" x1="0" y1="0" x2="1" y2="1">'
                    f'<stop offset="0" stop-color="{c0}"/><stop offset="1" stop-color="{c1}"/></linearGradient>')
    body = f"""
  <defs>{''.join(defs)}</defs>
  {''.join(petals)}
  <circle cx="512" cy="512" r="66" fill="{NAVY}"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 18: gradient triangle (Findroid-like)
def icon_18():
    body = f"""
  <defs>
    <linearGradient id="t" x1="0" y1="1" x2="1" y2="0">
      <stop offset="0" stop-color="{AB}"/>
      <stop offset="1" stop-color="{CY}"/>
    </linearGradient>
  </defs>
  <polygon points="512,208 792,700 232,700" fill="none" stroke="url(#t)"
           stroke-width="88" stroke-linejoin="round"/>
  <polygon points="512,432 570,532 512,632 454,532" fill="none" stroke="{W}"
           stroke-width="34" stroke-linejoin="round"/>
  <polygon points="512,432 570,532 512,632 454,532" fill="{W}" opacity="0"/>
  <circle cx="512" cy="532" r="26" fill="{W}"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 19: HA-like flat tile + target glyph
def icon_19():
    body = f"""
  <defs>
    <linearGradient id="tile" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#5e97cf"/>
      <stop offset="1" stop-color="#3e6ea8"/>
    </linearGradient>
  </defs>
  <rect width="1024" height="1024" fill="url(#tile)"/>
  <circle cx="512" cy="512" r="168" fill="none" stroke="{W}" stroke-width="46"/>
  <circle cx="512" cy="512" r="50" fill="{W}"/>
  <line x1="512" y1="252" x2="512" y2="316" stroke="{W}" stroke-width="46" stroke-linecap="round"/>
  <line x1="512" y1="708" x2="512" y2="772" stroke="{W}" stroke-width="46" stroke-linecap="round"/>
  <line x1="252" y1="512" x2="316" y2="512" stroke="{W}" stroke-width="46" stroke-linecap="round"/>
  <line x1="708" y1="512" x2="772" y2="512" stroke="{W}" stroke-width="46" stroke-linecap="round"/>
"""
    return ('<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" '
            'viewBox="0 0 1024 1024" role="img" aria-label="CalibRaw">\n' + body + "</svg>\n")

# ------------------------------------------------- 20: photo stack
def icon_20():
    body = f"""
  <defs>
    <linearGradient id="pg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#3e7bc4"/>
      <stop offset="1" stop-color="{CY}"/>
    </linearGradient>
    <clipPath id="fr"><rect x="264" y="324" width="460" height="460" rx="64"/></clipPath>
  </defs>
  <rect x="330" y="244" width="460" height="460" rx="64" fill="none"
        stroke="#39414f" stroke-width="26"/>
  <g clip-path="url(#fr)">
    <rect x="264" y="324" width="460" height="460" fill="url(#pg)"/>
    <circle cx="620" cy="452" r="52" fill="{W}"/>
    <polygon points="264,784 452,540 640,784" fill="#2e5f96"/>
    <polygon points="500,784 640,600 780,784" fill="#274f7d"/>
  </g>
  <rect x="264" y="324" width="460" height="460" rx="64" fill="none"
        stroke="{W}" stroke-width="26"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 21: nested arcs C
def icon_21():
    body = f"""
  <defs>
    <linearGradient id="a1" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="{CY}"/><stop offset="1" stop-color="{AB}"/>
    </linearGradient>
    <linearGradient id="a2" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="{AL}"/><stop offset="1" stop-color="#3e6ea8"/>
    </linearGradient>
    <linearGradient id="a3" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#b39ae8"/><stop offset="1" stop-color="#6f5cc8"/>
    </linearGradient>
  </defs>
  <path d="{arcpath(512, 512, 352, 46, 314)}" fill="none" stroke="url(#a1)" stroke-width="86" stroke-linecap="round"/>
  <path d="{arcpath(512, 512, 240, 46, 314)}" fill="none" stroke="url(#a2)" stroke-width="86" stroke-linecap="round"/>
  <path d="{arcpath(512, 512, 128, 46, 314)}" fill="none" stroke="url(#a3)" stroke-width="86" stroke-linecap="round"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 22: lens pebble blob
def icon_22():
    body = f"""
  <defs>
    <linearGradient id="pb" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#5ea9e8"/>
      <stop offset="0.6" stop-color="{AB}"/>
      <stop offset="1" stop-color="#2e5f96"/>
    </linearGradient>
  </defs>
  <path d="M 540 140
           C 760 160 890 320 872 520
           C 856 700 740 872 520 884
           C 300 896 148 740 152 528
           C 156 320 320 122 540 140 Z" fill="url(#pb)"/>
  <circle cx="512" cy="512" r="196" fill="none" stroke="{W}" stroke-width="40"/>
  <circle cx="512" cy="512" r="64" fill="{W}"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 23: aperture flower (overlapping circles)
def icon_23():
    cols = [("#5ea9e8", "#3e7bc4"), (CY, "#3fa8c8"), ("#7ee8d8", "#4fc4b8"),
            ("#9ab2f0", "#6f8fe0"), ("#b39ae8", "#8b7ad8"), (AL, AB)]
    defs, circ = [], []
    for k, (c0, c1) in enumerate(cols):
        defs.append(f'<linearGradient id="f{k}" x1="0" y1="0" x2="0" y2="1">'
                    f'<stop offset="0" stop-color="{c0}"/><stop offset="1" stop-color="{c1}"/></linearGradient>')
        cx, cy = polar(512, 512, 208, k * 60)
        circ.append(f'<circle cx="{cx:.1f}" cy="{cy:.1f}" r="208" fill="url(#f{k})" fill-opacity="0.88"/>')
    body = f"""
  <defs>{''.join(defs)}</defs>
  {''.join(circ)}
  <circle cx="512" cy="512" r="62" fill="{NAVY}"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 24: gradient shutter hexagon
def icon_24():
    verts = [polar(512, 512, 372, 60 * k) for k in range(6)]
    inners = [polar(512, 512, 150, 60 * k) for k in range(6)]
    lines = []
    for k in range(6):
        lines.append(f'<line x1="{inners[k][0]:.1f}" y1="{inners[k][1]:.1f}" '
                     f'x2="{verts[k][0]:.1f}" y2="{verts[k][1]:.1f}" '
                     f'stroke="{NAVY}" stroke-width="16"/>')
    poly = " ".join(pt(p) for p in verts)
    body = f"""
  <defs>
    <linearGradient id="hx" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#5ea9e8"/>
      <stop offset="0.55" stop-color="{AB}"/>
      <stop offset="1" stop-color="#2e5f96"/>
    </linearGradient>
  </defs>
  <polygon points="{poly}" fill="url(#hx)" stroke="url(#hx)" stroke-width="40" stroke-linejoin="round"/>
  {''.join(lines)}
  <polygon points="{' '.join(pt(p) for p in inners)}" fill="{NAVY}"/>
"""
    return head() + body + "</svg>\n"

# ------------------------------------------------- 25: node graph (HA-like glyph)
def icon_25():
    body = f"""
  <defs>
    <linearGradient id="ng" x1="0" y1="1" x2="1" y2="0">
      <stop offset="0" stop-color="{AB}"/>
      <stop offset="1" stop-color="{CY}"/>
    </linearGradient>
  </defs>
  <path d="M 512 780 L 512 560 M 512 560 L 322 372 M 512 560 L 702 372"
        fill="none" stroke="{W}" stroke-width="38" stroke-linecap="round" stroke-linejoin="round"/>
  <circle cx="512" cy="800" r="60" fill="{W}"/>
  <circle cx="310" cy="360" r="46" fill="url(#ng)"/>
  <circle cx="714" cy="360" r="46" fill="url(#ng)"/>
"""
    return head("#0a0c10") + body + "</svg>\n"

icons = {
    "16-fluid-c": icon_16(),
    "17-petal-pinwheel": icon_17(),
    "18-gradient-triangle": icon_18(),
    "19-ha-tile": icon_19(),
    "20-photo-stack": icon_20(),
    "21-nested-arcs": icon_21(),
    "22-lens-pebble": icon_22(),
    "23-flower": icon_23(),
    "24-shutter-hex": icon_24(),
    "25-node-graph": icon_25(),
}
for name, svg in icons.items():
    with open(os.path.join(OUT, f"{name}.svg"), "w") as f:
        f.write(svg)
print("wrote:", ", ".join(icons))