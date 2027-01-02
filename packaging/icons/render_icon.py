"""Renders the app icon: a ring with a sword through its gap, cut from card and lit from the upper left.

    blender -b --factory-startup --python-exit-code 1 --python packaging/icons/render_icon.py

Written for Blender 5.2. Run `cargo xtask icons` afterwards: it makes the desktop and store files from the tiles.
This writes
  - the light and the dark mark on transparency for macOS (CalibRaw.icon),
  - the dark mark on transparency for Android (drawable-nodpi), and
  - the dark tile as a square, CalibRawIcon.png, and a bolder one for small sizes, CalibRawIconSmall.png.
It prints the tile colours. They are repeated in CalibRaw.icon/icon.json, calibraw.svg and Android's values/colors.xml;
change them there too.

Lengths are pixels of the 1024 px tile with the origin at the ring's centre and y up. Heights are in units of 100 px.
"""

import math
import os
import struct
import sys
import tempfile
import zlib

import bpy
import numpy as np
from mathutils import Vector

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
ICONS = os.path.join(ROOT, "packaging/icons")
ANDROID = os.path.join(ROOT, "android/app/src/main/res")
SAMPLES = 256
TILE = 1024
# How far the mark sits left of the tile's centre, and as far below it: 20 px on the diagonal. With the ring centred,
# the sword's tip comes much closer to the edge than the ring does opposite it, and the lower left looks empty. The
# circle around the whole mark is centred 44 px right of and above the ring. Moving the mark that far makes the ring
# look off centre, so this was picked by eye. calibraw.svg and Android's ic_launcher_monochrome.xml repeat the shift.
OPTICAL_SHIFT = 14
# An adaptive icon layer is 108 dp wide and shows 72 dp of it, here the tile. At 92 % the sword's tip is 29.1 dp from
# the centre, inside the 33 dp safe zone: https://developer.android.com/develop/ui/views/launch/icon_design_adaptive
ANDROID_LAYER = 864
ANDROID_VIEW = TILE * 108 / 72 / 0.92

GOLD = "#F2A51E"
# Albedo of the tile, the ring and the blade.
COLOURS = {"light": ("#F3F1EC", "#14181F", "#222934"), "dark": ("#20252E", "#ECEAE4", "#EFEDE8")}


def linear(colour):
    channels = [int(colour[i : i + 2], 16) / 255 for i in (1, 3, 5)]
    return [c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in channels]


def encoded(values):
    values = np.clip(values, 0, 1)
    return np.where(values <= 0.0031308, values * 12.92, 1.055 * values ** (1 / 2.4) - 0.055)


def arc(cx, cy, radius, start, end, steps):
    turn = [start + (end - start) * i / steps for i in range(steps + 1)]
    return [(cx + radius * math.cos(a), cy + radius * math.sin(a)) for a in turn]


def trimmed(points, gap=24):
    """Drops points near either end, so that a rounded edge does not fold over at the corner."""
    first, last = points[0], points[-1]
    inner = [p for p in points[1:-1] if math.dist(p, first) > gap and math.dist(p, last) > gap]
    return [first, *inner, last]


def turned(points):
    """The sword is drawn pointing up, then turned 45 degrees clockwise."""
    k = math.sqrt(0.5)
    return [(k * x + k * y, -k * x + k * y) for x, y in points]


def outlines(bold):
    """Ring, blade (base left, base right, right shoulder, tip, left shoulder, ridge base, ridge top), guard, grip."""
    outer, inner, half, arm, guard, grip = (358, 250, 50, 100, 36, 30) if bold else (346, 254, 40, 89, 29, 24)
    shoulder = 384 if bold else 396
    start, end = math.radians(72), math.radians(378)
    ring = trimmed(arc(0, 0, outer, start, end, 260)) + trimmed(arc(0, 0, inner, end, start, 220))
    # The blade stops 1 px inside the guard, so that its ridge cannot push through the guard.
    base = -91 + guard - 1
    blade = [(-half, base), (half, base), (half, shoulder), (0, 470), (-half, shoulder), (0, base), (0, shoulder)]
    quarter = math.pi / 2
    guard_outline = arc(arm, -91, guard, -quarter, quarter, 40) + arc(-arm, -91, guard, quarter, 3 * quarter, 40)
    grip_outline = [(grip, -91), (-grip, -91), *arc(0, grip - 206, grip, math.pi, 2 * math.pi, 40)]
    return ring, turned(blade), turned(guard_outline), turned(grip_outline)


def material(colour, roughness=0.8, specular=0.2):
    result = bpy.data.materials.new("card")
    result.use_nodes = True
    inputs = result.node_tree.nodes["Principled BSDF"].inputs
    inputs["Base Color"].default_value = (*linear(colour), 1)
    inputs["Roughness"].default_value = roughness
    inputs["Specular IOR Level"].default_value = specular
    return result


def add(name, data):
    result = bpy.data.objects.new(name, data)
    bpy.context.scene.collection.objects.link(result)
    return result


def card(points, top, bevel, surface):
    """A sheet from the tile up to `top` whose rounded edge stays inside the outline."""
    curve = bpy.data.curves.new("card", "CURVE")
    curve.dimensions, curve.fill_mode = "2D", "BOTH"
    spline = curve.splines.new("POLY")
    spline.points.add(len(points) - 1)
    spline.use_cyclic_u = True
    for point, (x, y) in zip(spline.points, points):
        point.co = (x / 100, y / 100, 0, 1)
    curve.bevel_depth, curve.bevel_resolution, curve.offset = bevel, 8, -bevel
    curve.extrude = top / 2 - bevel
    curve.materials.append(surface)
    result = add("card", curve)
    result.location.z = top / 2
    return result


def ridged(points, edge, ridge, surface):
    """The blade: two facets that meet in a ridge and catch the light differently."""
    at = [(x / 100, y / 100) for x, y in points]
    vertices = [(*p, 0) for p in at[:5]] + [(*p, edge) for p in at[:5]] + [(*p, ridge) for p in at[5:]]
    sides = [(i, (i + 1) % 5, 5 + (i + 1) % 5, 5 + i) for i in range(5)]
    facets = [(6, 7, 11, 10), (7, 8, 11), (8, 9, 11), (9, 5, 10, 11), (5, 6, 10)]
    mesh = bpy.data.meshes.new("blade")
    mesh.from_pydata(vertices, [], [(0, 4, 3, 2, 1), *sides, *facets])
    mesh.materials.append(surface)
    result = add("blade", mesh)
    bevel = result.modifiers.new("edge", "BEVEL")
    bevel.width, bevel.segments = 0.018, 3
    return result


def build(appearance, bold):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    devices = bpy.context.preferences.addons["cycles"].preferences
    try:
        devices.compute_device_type = "OPTIX"
        devices.get_devices()
        for device in devices.devices:
            device.use = device.type == "OPTIX"
        scene.cycles.device = "GPU" if any(device.use for device in devices.devices) else "CPU"
    except TypeError:  # this build has no OptiX
        scene.cycles.device = "CPU"
    scene.cycles.denoising_use_gpu = scene.cycles.device == "GPU"
    scene.cycles.samples, scene.cycles.use_denoising, scene.cycles.seed = SAMPLES, True, 3
    # Light bounced between the parts would show as an orange glow around the hilt.
    scene.cycles.diffuse_bounces, scene.cycles.glossy_bounces = 0, 1
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.image_settings.color_depth = "32"

    world = bpy.data.worlds.new("sky")
    world.use_nodes = True
    world.node_tree.nodes["Background"].inputs["Color"].default_value = (1, 1, 1, 1)
    world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.44
    scene.world = world
    sun = bpy.data.lights.new("window", "SUN")
    sun.angle, heading, height = math.radians(9), math.radians(-40), math.radians(48)
    sun.energy = 0.53 * math.pi / math.sin(height)  # adds 53 % of white to the level tile
    towards = (math.sin(heading) * math.cos(height), math.cos(heading) * math.cos(height), math.sin(height))
    add("window", sun).rotation_euler = Vector(towards).to_track_quat("Z", "Y").to_euler()

    camera = bpy.data.cameras.new("camera")
    camera.type = "ORTHO"
    scene.camera = add("camera", camera)
    scene.camera.location = (OPTICAL_SHIFT / 100, OPTICAL_SHIFT / 100, 30)

    tile_colour, ring_colour, blade_colour = COLOURS[appearance]
    bpy.ops.mesh.primitive_plane_add(size=60)
    tile = bpy.context.object
    tile.data.materials.append(material(tile_colour, 0.9, 0.1))
    ring, blade, guard, grip = outlines(bold)
    gold = material(GOLD)
    parts = [
        card(ring, 0.24, 0.02, material(ring_colour)),
        ridged(blade, 0.3, 0.44, material(blade_colour, 0.7, 0.05 if appearance == "dark" else 0.2)),
        card(grip, 0.38, 0.03, gold),
        card(guard, 0.6, 0.03, gold),
    ]
    return scene, tile, parts


def shoot(scene, size, view):
    """Renders `view` px of the tile's scale at `size` px and returns linear RGBA, top row first."""
    scene.camera.data.ortho_scale = view / 100
    scene.render.resolution_x = scene.render.resolution_y = size
    with tempfile.TemporaryDirectory() as folder:
        scene.render.filepath = os.path.join(folder, "pass.exr")
        bpy.ops.render.render(write_still=True)
        image = bpy.data.images.load(scene.render.filepath)
        pixels = np.empty(size * size * 4, np.float32)
        image.pixels.foreach_get(pixels)
        bpy.data.images.remove(image)
    return pixels.reshape(size, size, 4)[::-1].astype(float)


def layers(appearance, size, view, bold=False):
    """The flat tile colour, and the mark with its shadow as straight-alpha sRGB, both from 0 to 1."""
    scene, tile, parts = build(appearance, bold)
    full = encoded(shoot(scene, size, view)[..., :3])
    for part in parts:
        part.visible_camera = False
    shaded = encoded(shoot(scene, size, view)[..., :3])
    for part in parts:
        part.visible_camera = True
    tile.visible_camera = False
    scene.render.film_transparent = True
    coverage = shoot(scene, size, view)[..., 3:]

    corner = size // 20
    flat = np.round(np.median(full[:corner, :corner].reshape(-1, 3), 0) * 255) / 255

    def shadow(image):  # as black over the tile; the offset drops render noise on the bare tile
        return np.clip((1 - (image / flat).mean(-1, keepdims=True) - 0.008) / 0.992, 0, 1)

    bare = coverage < 1e-3
    alpha = np.where(bare, shadow(full), coverage + (1 - coverage) * shadow(shaded))
    # Blender blends light and icon renderers blend encoded colours, so an edge pixel may need more alpha than its
    # coverage to reach the rendered colour.
    needed = np.maximum((full - flat) / (1 - flat), 1 - full / flat).max(-1, keepdims=True)
    alpha = np.where(bare, alpha, np.clip(np.maximum(alpha, needed), 0, 1))
    border = size // 108  # bare tile, where the denoiser leaves specks
    alpha[:border] = alpha[-border:] = 0
    alpha[:, :border] = alpha[:, -border:] = 0
    visible = ~bare & (alpha > 1e-4)
    colour = np.where(visible, np.clip((full - (1 - alpha) * flat) / np.maximum(alpha, 1e-4), 0, 1), 0)
    return flat, np.concatenate([colour, alpha], -1)


def write_png(path, pixels):
    """Writes 8-bit RGB or RGBA with Paeth filtering (PNG specification, section 9)."""
    data = np.round(np.clip(pixels, 0, 1) * 255).astype(np.int16)
    height, width, channels = data.shape
    left, up, corner = np.zeros_like(data), np.zeros_like(data), np.zeros_like(data)
    left[:, 1:], up[1:], corner[1:, 1:] = data[:, :-1], data[:-1], data[:-1, :-1]
    estimate = left + up - corner
    a, b, c = abs(estimate - left), abs(estimate - up), abs(estimate - corner)
    nearest = np.where((a <= b) & (a <= c), left, np.where(b <= c, up, corner))
    rows = ((data - nearest) % 256).astype(np.uint8).reshape(height, -1)
    body = np.concatenate([np.full((height, 1), 4, np.uint8), rows], 1).tobytes()

    def chunk(kind, payload):
        return struct.pack(">I", len(payload)) + kind + payload + struct.pack(">I", zlib.crc32(kind + payload))

    header = struct.pack(">IIBBBBB", width, height, 8, 6 if channels == 4 else 2, 0, 0, 0)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as file:
        file.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"sRGB", b"\0"))
        file.write(chunk(b"IDAT", zlib.compress(body, 9)) + chunk(b"IEND", b""))


def square(flat, mark):
    return mark[..., :3] * mark[..., 3:] + flat * (1 - mark[..., 3:])


def main():
    for appearance in ("light", "dark"):
        flat, mark = layers(appearance, TILE, TILE)
        write_png(os.path.join(ICONS, f"CalibRaw.icon/Assets/{appearance.title()}.png"), mark)
        print(f"{appearance} tile: #" + "".join(f"{round(c * 255):02X}" for c in flat))
    write_png(os.path.join(ICONS, "CalibRawIcon.png"), square(flat, mark))
    write_png(os.path.join(ICONS, "CalibRawIconSmall.png"), square(*layers("dark", TILE, TILE, bold=True)))
    _, mark = layers("dark", ANDROID_LAYER, ANDROID_VIEW)
    write_png(os.path.join(ANDROID, "drawable-nodpi/calibraw_icon_foreground.png"), mark)


if __name__ == "__main__":
    main()
    sys.stdout.flush()
