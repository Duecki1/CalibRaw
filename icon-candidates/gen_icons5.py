#!/usr/bin/env python3
"""CalibRaw icon candidates 31-35.

Second round, after review of the first. This round gives each candidate a
distinct material treatment, grounded in current RAW/camera app icons
(Lightroom monogram on navy, Halide embossed metal, Photomator glossy orb on
light tile, Blackmagic lens barrel, darktable colour wheel) and the 2025/26
language: one dominant object, real-looking materials, depth from lighting.

Palette stays on the Moduwu dark theme: window #121418, panel #181A1F,
border #30343C, accent #4F84B9, bright #7EAAD5, cyan #59D0E8.
"""
import math, os, subprocess

OUT = os.path.dirname(os.path.abspath(__file__))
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

HEAD = ('<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" '
        'viewBox="0 0 1024 1024" role="img" aria-label="CalibRaw">\n')

# ------------------------------------------------- 31: monogram C on navy
def icon_31():
    r = 300.0
    p1, p2 = polar(512, 512, r, -38), polar(512, 512, r, 38)
    dot = polar(512, 512, r, 0)
    body = f"""
  <defs>
    <linearGradient id="c" gradientUnits="userSpaceOnUse"
                    x1="212" y1="812" x2="812" y2="212">
      <stop offset="0%" stop-color="{AB}"/>
      <stop offset="60%" stop-color="{AL}"/>
      <stop offset="100%" stop-color="{CY}"/>
    </linearGradient>
    <radialGradient id="vig" cx="50%" cy="42%" r="80%">
      <stop offset="0%" stop-color="#1a2635"/>
      <stop offset="100%" stop-color="#0a111c"/>
    </radialGradient>
  </defs>
  <rect width="1024" height="1024" fill="url(#vig)"/>
  <path d="M {pt(p1)} A {r} {r} 0 1 0 {pt(p2)}" fill="none"
        stroke="url(#c)" stroke-width="168"/>
  <circle cx="{dot[0]:.1f}" cy="{dot[1]:.1f}" r="46" fill="{W}"/>
"""
    return HEAD + body + "</svg>\n"

# ------------------------------------------------- 32: embossed metal aperture
def icon_32():
    brushed = []
    for k in range(46):
        r = 40 + k * 16
        col = "#ffffff" if k % 2 else "#000000"
        op = 0.05 if k % 2 else 0.07
        brushed.append(f'<circle cx="512" cy="512" r="{r}" fill="none" '
                       f'stroke="{col}" stroke-opacity="{op}" '
                       f'stroke-width="8"/>')
    ri, R = 150.0, 330.0
    blades, blades_hi = [], []
    for k in range(6):
        a = k * 60
        q = [polar(512, 512, ri, a + 22), polar(512, 512, R, a),
             polar(512, 512, R, a + 60), polar(512, 512, ri, a + 60)]
        d = (f"M {pt(q[0])} L {pt(q[1])} A {R} {R} 0 0 1 {pt(q[2])} "
             f"L {pt(q[3])} Z")
        blades_hi.append(f'<path d="{d}" fill="none" stroke="#ffffff" '
                         f'stroke-opacity="0.20" stroke-width="10" '
                         f'stroke-linejoin="round" transform="translate(5 7)"/>')
        blades.append(f'<path d="{d}" fill="#0b0e12" stroke="{W}" '
                      f'stroke-opacity="0.16" stroke-width="8" '
                      f'stroke-linejoin="round"/>')
    hexa = " ".join(pt(polar(512, 512, ri, k * 60 + 22)) for k in range(6))
    body = f"""
  <defs>
    <radialGradient id="metal" cx="42%" cy="36%" r="85%">
      <stop offset="0%" stop-color="#3a3e46"/>
      <stop offset="55%" stop-color="#23262c"/>
      <stop offset="100%" stop-color="#121418"/>
    </radialGradient>
    <radialGradient id="jewel" cx="40%" cy="36%" r="80%">
      <stop offset="0%" stop-color="#bfeef8"/>
      <stop offset="45%" stop-color="{CY}"/>
      <stop offset="100%" stop-color="#2a6a80"/>
    </radialGradient>
  </defs>
  <rect width="1024" height="1024" fill="url(#metal)"/>
  {''.join(brushed)}
  <circle cx="512" cy="512" r="392" fill="none" stroke="#0b0d10"
        stroke-width="12"/>
  <circle cx="512" cy="516" r="392" fill="none" stroke="#ffffff"
        stroke-opacity="0.14" stroke-width="6"/>
  <circle cx="512" cy="512" r="330" fill="#0b0e12"/>
  {''.join(blades_hi)}
  {''.join(blades)}
  <polygon points="{hexa}" fill="url(#jewel)"/>
  <ellipse cx="466" cy="452" rx="52" ry="26" fill="#ffffff" opacity="0.55"
           transform="rotate(-30 466 452)"/>
"""
    return HEAD + body + "</svg>\n"

# ------------------------------------------------- 33: scope waveform
def icon_33():
    grid_v = "".join(
        f'<line x1="{x}" y1="0" x2="{x}" y2="1024" stroke="{W}" '
        f'stroke-opacity="0.06" stroke-width="4"/>' for x in range(128, 1024, 128))
    grid_h = "".join(
        f'<line x1="0" y1="{y}" x2="1024" y2="{y}" stroke="{W}" '
        f'stroke-opacity="0.06" stroke-width="4"/>' for y in range(128, 1024, 128))
    trace = ("M 96 760 Q 176 760 208 640 Q 240 520 300 520 Q 360 520 392 380 "
             "Q 424 240 480 240 Q 536 240 568 420 Q 600 600 664 600 "
             "Q 728 600 760 470 Q 792 340 856 340 Q 920 340 928 480")
    body = f"""
  <defs>
    <linearGradient id="spec" gradientUnits="userSpaceOnUse"
                    x1="96" y1="0" x2="928" y2="0">
      <stop offset="0%" stop-color="{AB}"/>
      <stop offset="55%" stop-color="{CY}"/>
      <stop offset="100%" stop-color="{VI}"/>
    </linearGradient>
    <filter id="glow" x="-40%" y="-40%" width="180%" height="180%">
      <feGaussianBlur stdDeviation="26"/>
    </filter>
  </defs>
  <rect width="1024" height="1024" fill="#0a0d12"/>
  {grid_v}{grid_h}
  <path d="{trace}" fill="none" stroke="url(#spec)" stroke-width="34"
        stroke-linecap="round" stroke-linejoin="round" filter="url(#glow)"
        opacity="0.8"/>
  <path d="{trace}" fill="none" stroke="url(#spec)" stroke-width="16"
        stroke-linecap="round" stroke-linejoin="round"/>
  <circle cx="480" cy="240" r="30" fill="{W}"/>
"""
    return HEAD + body + "</svg>\n"

# ------------------------------------------------- 34: glossy coated orb, light tile
def icon_34():
    body = f"""
  <defs>
    <radialGradient id="paper" cx="50%" cy="38%" r="85%">
      <stop offset="0%" stop-color="#fbfaf7"/>
      <stop offset="100%" stop-color="#e9e6df"/>
    </radialGradient>
    <radialGradient id="orb" cx="38%" cy="32%" r="86%">
      <stop offset="0%" stop-color="#e6fbff"/>
      <stop offset="26%" stop-color="{CY}"/>
      <stop offset="55%" stop-color="{AB}"/>
      <stop offset="78%" stop-color="{VI}"/>
      <stop offset="100%" stop-color="#232a3e"/>
    </radialGradient>
    <linearGradient id="sheen" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#7ef0d0" stop-opacity="0.55"/>
      <stop offset="100%" stop-color="#e07ab0" stop-opacity="0.28"/>
    </linearGradient>
    <filter id="soft" x="-40%" y="-40%" width="180%" height="180%">
      <feGaussianBlur stdDeviation="22"/>
    </filter>
    <clipPath id="orbclip">
      <circle cx="512" cy="500" r="300"/>
    </clipPath>
  </defs>
  <rect width="1024" height="1024" fill="url(#paper)"/>
  <ellipse cx="512" cy="836" rx="250" ry="46" fill="#1a1c20" opacity="0.20"
           filter="url(#soft)"/>
  <circle cx="512" cy="500" r="300" fill="url(#orb)"/>
  <g clip-path="url(#orbclip)">
    <path d="M 236 452 A 300 300 0 0 1 724 236 L 676 322 A 236 236 0 0 0 318 496 Z"
          fill="url(#sheen)"/>
    <path d="M 300 760 A 300 300 0 0 0 780 640 L 726 588 A 236 236 0 0 1 352 692 Z"
          fill="url(#sheen)" opacity="0.7"/>
    <ellipse cx="420" cy="360" rx="120" ry="70" fill="#ffffff" opacity="0.75"
             transform="rotate(-28 420 360)"/>
    <ellipse cx="600" cy="700" rx="150" ry="60" fill="{CY}" opacity="0.30"
             transform="rotate(-18 600 700)"/>
  </g>
  <circle cx="512" cy="500" r="300" fill="none" stroke="#ffffff"
        stroke-opacity="0.5" stroke-width="6"/>
"""
    return HEAD + body + "</svg>\n"

# ------------------------------------------------- 35: spectrum ribbon
def icon_35():
    body = f"""
  <defs>
    <linearGradient id="rib" gradientUnits="userSpaceOnUse"
                    x1="140" y1="820" x2="900" y2="220">
      <stop offset="0%" stop-color="{AB}"/>
      <stop offset="40%" stop-color="{CY}"/>
      <stop offset="72%" stop-color="{VI}"/>
      <stop offset="100%" stop-color="#d87ab0"/>
    </linearGradient>
    <radialGradient id="bg" cx="50%" cy="45%" r="80%">
      <stop offset="0%" stop-color="#181c26"/>
      <stop offset="100%" stop-color="#0b0d13"/>
    </radialGradient>
    <filter id="glow" x="-40%" y="-40%" width="180%" height="180%">
      <feGaussianBlur stdDeviation="30"/>
    </filter>
  </defs>
  <rect width="1024" height="1024" fill="url(#bg)"/>
  <path d="M 120 800 C 360 700 420 470 640 330 C 760 254 840 240 920 244
           L 920 380 C 850 376 780 390 690 446 C 500 566 450 780 250 880 Z"
        fill="url(#rib)" filter="url(#glow)" opacity="0.55"/>
  <path d="M 120 800 C 360 700 420 470 640 330 C 760 254 840 240 920 244
           L 920 380 C 850 376 780 390 690 446 C 500 566 450 780 250 880 Z"
        fill="url(#rib)"/>
  <path d="M 150 880 C 386 782 446 552 664 412 C 776 340 852 322 924 324"
        fill="none" stroke="url(#rib)" stroke-width="30"
        stroke-linecap="round" opacity="0.45"/>
  <circle cx="908" cy="286" r="26" fill="{W}"/>
"""
    return HEAD + body + "</svg>\n"

CANDIDATES = [
    ("31-monogram-c", icon_31),
    ("32-metal-aperture", icon_32),
    ("33-scope-wave", icon_33),
    ("34-glass-orb", icon_34),
    ("35-spectrum-ribbon", icon_35),
]

def main():
    for name, fn in CANDIDATES:
        svg_path = os.path.join(OUT, name + ".svg")
        with open(svg_path, "w") as fh:
            fh.write(fn())
        subprocess.run(["rsvg-convert", "-w", "1024", "-h", "1024",
                        "-o", os.path.join(OUT, name + ".png"), svg_path],
                       check=True)
    print("rendered:", [n for n, _ in CANDIDATES])

if __name__ == "__main__":
    main()
