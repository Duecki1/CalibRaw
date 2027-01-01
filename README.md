<div align="center">
<img width="1920" height="1050" alt="image" src="https://github.com/user-attachments/assets/5db75716-05a4-4c1a-a55a-f6f25b64ab4c" />

# CalibRaw

**A free, open-source RAW photo editor for Linux, Android, Windows and macOS, with a complete photo-development workflow and AI tools that run locally.**

[![Latest release](https://img.shields.io/github/v/release/Duecki1/CalibRaw?label=Download&color=brightgreen)](https://github.com/Duecki1/CalibRaw/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/License-GPL--3.0--or--later-blue.svg)](COPYING)
[![Language: Rust](https://img.shields.io/badge/Language-Rust_1.95+-orange.svg)](https://www.rust-lang.org/)
[![Graphics: wgpu](https://img.shields.io/badge/Graphics-wgpu_%2F_WGSL-red.svg)](https://wgpu.rs/)
[![Platform](https://img.shields.io/badge/Platform-Linux_%7C_Android_%7C_Windows_%7C_macOS-green.svg)](https://github.com/Duecki1/CalibRaw/releases/latest)

[**Download**](#download) • [**Why CalibRaw**](#why-calibraw) • [**Features**](#key-features) • [**FAQ**](#faq) • [**Supported Formats**](#supported-formats) • [**Building**](#building-from-source)

[**Website**](https://calibraw.dueckis.de) • [**Discord**](https://discord.gg/yrY3JDJKsr) • [**Instagram**](https://www.instagram.com/calib.raw/)

</div>

<img width="1920" height="1050" alt="image" src="https://github.com/user-attachments/assets/37cadf19-a1a9-4d87-a767-213ccd1e9a89" />


<table>
  <tr>
    <td width="50%" align="center">
      <strong>Library</strong><br />
      <img width="100%" alt="Desktop library with folders, photo thumbnails and ratings" src="docs/images/demos/library.png" />
    </td>
    <td width="50%" align="center">
      <strong>AI Masks</strong><br />
      <img width="100%" alt="Animated demo of AI subject masking and separate subject and background adjustments" src="docs/images/demos/develop-masks-subject.gif" />
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <strong>Effects</strong><br />
      <img width="100%" alt="Animated demo of fog amount, density and scene depth controls" src="docs/images/demos/develop-effects-fog.gif" />
    </td>
    <td width="50%" align="center">
      <strong>Android</strong><br />
      <img width="100%" alt="Android library, color controls and AI subject mask" src="docs/images/demos/mobile-combined-transparent.png" />
    </td>
  </tr>
</table>

Edit RAW files with sliders, curves, color grading and masks. AI tools can select a subject or the sky, remove objects and denoise high-ISO photos. Everything runs **on your device**, without an account or subscription.

---

## Download

| Platform | Get it |
| --- | --- |
| **Linux** (x86_64 / ARM64) | [Flathub](https://flathub.org/en/apps/io.github.Duecki1.CalibRaw), or `.AppImage` or `.deb` (Debian 13+, Ubuntu 24.04+) from the [latest release](https://github.com/Duecki1/CalibRaw/releases/latest) |
| **Android** (ARM64) | [Google Play](https://play.google.com/store/apps/details?id=de.duecki.calibraw), [F-Droid](https://f-droid.org/packages/de.duecki.calibraw/), or `.apk` from the [latest release](https://github.com/Duecki1/CalibRaw/releases/latest) |
| **Windows** (x86_64 / ARM64) | Installer or portable `.zip` from the [latest release](https://github.com/Duecki1/CalibRaw/releases/latest) |
| **macOS** (Apple Silicon / Intel) | `.zip` from the [latest release](https://github.com/Duecki1/CalibRaw/releases/latest) |

Once installed, CalibRaw appears in "Open with" for RAW, TIFF, JPEG and PNG
files, and opens a photo chosen there in the window already running:

- **Linux:** Flatpak and `.deb` register it. An AppImage does once an
  integration tool such as AppImageLauncher or Gear Lever installs its desktop
  entry.
- **Windows:** the installer registers it. The portable `.zip` registers
  nothing; choose "Choose another app" and browse to `calibraw.exe`.
- **macOS:** Finder's Open With lists the app.

AI models are downloaded once, on first use and only after you agree; they are verified by SHA-256 and then run offline.

### Graphics requirements

CalibRaw processes photos on the GPU through Vulkan, Direct3D 12 or Metal. OpenGL is not supported: a GPU whose only driver is OpenGL cannot be used, and CalibRaw shows an "Unsupported graphics driver" notice instead of the editor.

| Platform | Needs |
| --- | --- |
| **Linux** | A Vulkan driver. GPUs without one (for example Intel Haswell, whose Mesa Vulkan driver `hasvk` is not conformant and hidden) can run on the CPU with Mesa's software driver lavapipe (`mesa-vulkan-drivers` or `vulkan-swrast`), which is slow. |
| **Android** | A Vulkan-capable GPU and driver. |
| **Windows** | Direct3D 12 or Vulkan. Without either, Windows' software renderer (WARP) is used. |
| **macOS** | Metal. |

Where more than one graphics API works, such as Direct3D 12 and Vulkan on Windows, Settings > Performance > Graphics backend chooses one; it applies from the next start. `WGPU_BACKEND` (for example `vulkan`) limits which APIs CalibRaw may use and takes precedence.

---

## Why CalibRaw

- **Photo-development controls:** Light, Tone Curve, Color, Color Mixer, Color Grading, Detail, Optics, Effects and Masks panels, with a scene-referred pipeline, Sigmoid tone mapping and highlight recovery.
- **Offline AI:** Subject, sky, depth and click-to-select object masks, AI Remove (Big-LaMa or optional FLUX on desktop) that blends its fill into your photo's grain, and Greycard denoise for Bayer and X-Trans RAWs.
- **Native interface and GPU processing:** Written in Rust with `wgpu`, WGSL compute shaders and an `egui` interface.
- **Android support:** The Android app uses the same engine and `.calibraw` sidecars as the desktop app, with layouts for touch controls.
- **Broad camera support:** Opens RAW files supported by LibRaw and Rawler, covering a wide range of camera makers and models; see the linked support lists below.
- **Fast library browsing:** Generates proxy-based previews and caches thumbnails and display metadata for quicker browsing.
- **Library organization:** Filter photos by rating, pick/reject flags, color labels, edits, camera, lens, ISO and focal length, and sort by file modification date, filename, file size, rating or flag.
- **Effects with masks:** Apply depth-based fog and relighting, smoke, light rays, glow, halation, edge glow, neon and lens, motion, radial or tilt-shift blur to the whole photo or inside a mask.
- **Edit Replay:** Export a 30 FPS MP4 showing your edit step by step for Reels, Shorts or before/after posts, or a vertical Showcase that draws your masks and then reveals the edit.

---

## Key Features

- **Rust & GPU Compute:** Built with `egui` and `wgpu`, with compute shaders for image processing.
- **Color Grading & Point Color:** Sample colors directly with an eyedropper, fine-tune custom Hue, Saturation, and Luminance ranges, and preview affected areas with a live selection mask.
- **Demosaicing:** Shader-based Bayer RCD, Fujifilm X-Trans (Markesteijn 3-pass), and Dual Demosaicing to reduce noise and artifacts in high-ISO images.
- **Sigmoid Tone Mapping:** Smooth highlight roll-off inspired by modern scene-referred color workflows, paired with guided and LCh highlight recovery.
- **Local AI Tools (Offline):** Subject, sky, depth and object masks, AI Denoise, and AI Remove.
- **Android App:** An ARM64 NDK build with 16 KB memory page support, touch layouts, and MediaStore exporting.
- **Non-Destructive Edits:** All sliders, curves, and masks are saved to lightweight `.calibraw` JSON sidecar files. Importing a photo brings its sidecar and XMP file along; on Android, select them together with the photo.
- **Virtual Copies:** Give a photo several independent edits without copying its file; each copy has its own sidecar, rating, flag and color label.
- **Focus Check:** Show every photo in the library at 100% where the camera focused, or go through them in Quick preview, which shows their metadata, marks the focus point and outlines what is sharp. The sharpest frame of a burst is marked, and possibly soft photos can be filtered. The focus point is read from the files of Canon, Nikon Z, Sony, Fujifilm, Panasonic, Leica and Olympus/OM System cameras and from the standard EXIF field; without one, the middle of the photo is shown.
- **Presets:** Save any combination of adjustment groups, masks and profile choices as a named preset, apply it in Develop or to a whole Library selection, and share it as a `.calibraw-preset` file. Imported `.xmp` presets stay as their source, so unsupported settings are kept for later versions; their tone curves, Point Color, lens corrections and Subject, Background, Sky, gradient and luminance-range masks are translated on load.
- **LUTs:** Import `.cube` 3D LUTs, or link a folder of them and use its files where they are, and apply one per photo with an Amount slider. Batch exports can apply a preset and a LUT to every photo without changing their edits.
- **Batch Edit:** Turn AI Denoise and lens correction on for a whole Library selection, each photo with its own lens, or change exposure, tone, color and orientation starting from each photo's own settings.
- **Tiled Export & CLI:** Exports large RAW files in tiles to avoid GPU memory limits, plus a command-line tool for batch rendering.
- **JPEG XL Export:** Exports lossless `.jxl` images at 8-bit or 16-bit precision, including EXIF metadata when enabled.
- **Edit Replay:** Export a short 30 FPS MP4 that replays the current edit by category.

---

## Tooling & Workflow

### Color & Tone
- **Point Color:** Sample a color in global or mask HSL controls, refine its Hue/Saturation/Luminance span, preview the selected range, and apply targeted shifts.
- **8-Band Color Mixer:** Adjust Hue, Saturation, and Luminance across 8 individual color bands.
- **Black & White:** Switch the Color panel to B&W and mix the grey from the photo's colors in the B&W Mix, globally or inside a mask, like a color filter on black-and-white film, then tone it with Color Grading.
- **3-Way Color Grading:** Dedicated Shadows, Midtones, Highlights, and Global color wheels mapped through Oklab color space.
- **Tone Curves:** Master curve applied to RGB with a hue lock, so contrast raises saturation, and individual Red, Green, and Blue splines with monotonic limits.
- **Sigmoid Tone Mapping:** Provides smooth, film-like highlight compression without harsh clipping.

### Demosaicing & Corrections
- **Bayer RCD:** Directional interpolation for standard Bayer sensors.
- **Fujifilm X-Trans:** Directional derivative and homogeneity demarcation pipeline for Fuji sensors.
- **Dual Demosaicing:** Blends edge-preserving and smoothed passes to suppress chroma noise at high ISOs.
- **Automatic Lens Correction:** Matches available camera and lens profiles through Lensfun and can automatically correct distortion, chromatic aberration and vignetting.
- **Chromatic Aberration Removal:** Works with any lens, profiled or not. Measures how far red and blue sit from green across the frame and moves them back into place, then removes the purple, blue and green fringes that remain along high-contrast edges.
- **HDR Merge:** Combine multiple bracketed RAW exposures into one extended-range image.
- **Focus Stacking:** Combine RAW frames focused at different distances into one image that is sharp throughout.
- **Long Exposure:** Merge a sequence shot from a tripod into one long exposure that smooths what moves or keeps the light trails.
- **Star Trails:** Merge photos of the night sky into star trails, leaving out most of the noise and hot pixels such stacks collect.
- **Burst Denoise:** Align a burst of equal RAW exposures and average out its noise. Where something moved, one photo is kept.

### Masking & AI
- **Masks:** Brush, Linear Gradient, Radial Gradient, and Shape masks with independent curves and adjustments.
- **AI Masks:** Subject and background (BiRefNet), sky (SkySeg U2Net, or DA3Metric-Large at High quality), depth range (experimental; Distill-Any-Depth, with MoGe-2 normals and sky), click-to-select objects (SAM 2.1), and people with their face, skin, hair, clothes, lips, teeth or glasses on desktop (RF-DETR-Seg and Sapiens2, with BiRefNet outlines at High quality).
- **AI Remove:** Big-LaMa is the default. On desktop, AI model quality also offers FLUX 512 and FLUX 1024. Both use a shared 4.35 GB download. Only selected pixels are filled, and the original photo supplies the grain.
- **Clone & Heal:** Classic retouching brushes with aligned, fixed and registered source modes.
- **AI Denoise:** Greycard works directly on Bayer and X-Trans sensor data. Choose Greycard Fast (default, 9.2 MB) or Greycard Best (37.8 MB) in Settings → AI → AI denoise quality. Saved results keep their pixels. To apply a different model to a photo, switch AI Denoise off and back on.
- **Privacy:** Every model runs on your device. Models are downloaded only after you agree, and verified by SHA-256.

### Creative Effects

Apply effects to the whole photo or stack them on a local mask. The Effects card adds Glow, Halation, Grain and Vignette in one click; every effect is in the Add menu. Each card keeps its main controls visible, with optional details collapsed. Hide a card to compare, reset its settings, or remove it independently. While their card is open, Relight, Light Rays, Radial Blur, Tilt-Shift and Vignette also show controls on the photo: drag a light or center into place, and rotate or widen the Tilt-Shift focus band directly.

- **Blur & Movement:** Soften distractions with Blur, shape bokeh with Lens Blur and keep a range of depths in focus, add directional trails with Motion Blur, zoom or spin with Radial Blur, or keep a band in focus with Tilt Shift. Feather the mask for a smooth transition.
- **Glow & Light Rays:** Glow spreads colored light from bright pixels selected by the mask, as Bloom, Diffusion, Halation, Motion or Streak, as Star rays with 4, 6 or 8 points, or as Shapes: hearts, stars, sparkles, polygons, rings and circles around each light; Dispersion spreads red wider than blue, as diffraction does, and Split pulls the glow's red and blue apart, along a direction or outward from the center, while the photo stays in place; lower Core to keep a bright glow coloured instead of burning white. Turn on Self-illuminating to let the mask itself emit light, which Scene light lets fall on the surroundings, Fog and Smoke. Light Rays uses the mask to shape light shafts. Both can spread beyond the selection. Drag position pads to place a center or source; Precise position also lets you place a ray source beyond the image.
- **Relight:** Add a light that shapes the scene in depth. Drag the light on the photo (or use the same position pad as Light Rays) and scroll over it to move it in front of or behind the subject, and let nearer objects cast soft shadows. Surfaces facing the light brighten most; Ambient light dims the existing light for a stronger key light. Scene depth is generated automatically.
- **Edge Glow & Neon:** Trace image contours with colored outlines and halos. Both effects stay inside the mask; Neon's Original image control retains the photo behind the lines, and its Scene light lets the lines light their surroundings.
- **Fog & Smoke:** Add atmospheric haze or textured plumes. Fog's Scene depth control builds haze with distance; turn it off for an even-distance veil. Light glow makes both glow around Relight, Light Rays, Glow and Neon lights; Image lights adds the photo's own lamps, signs and lit windows in their colours.
- **Grain:** Add photographic texture with adjustable size, roughness, color, and seed. Use a local mask for selective grain or Fullscreen for a film finish.
- **Halation:** Add warm halos around bright highlights, with radius, highlight threshold, and warmth controls. The halo appears only inside the mask, including light from nearby highlights outside it.
- **Vignette:** Darken edges with negative amounts or brighten them with positive amounts. Adjust the falloff, shape, center, and highlight protection. Its center follows the cropped, rotated frame; the other position pads use the full image.
- **Surface:** Change how a material looks through the contrast of the photo's own detail, on any colour of surface. Shine takes highlights from matte to wet and glossy, Glow flattens or lifts the soft, broad sheen, Pores & Lines smooths or roughens pores and wrinkles, and Blotches cleans or weathers the surface. Mask skin, leather, paint or stone to change only that.
- **Pixelate:** Turn selected areas into a mosaic with adjustable block size.
- **Color Fringe:** Split edges into red, green and blue fringes, outward from the image center as a lens does (Lens) or along one direction (Shift). Prism spreads the three copies into a rainbow.

---

## FAQ

**How is CalibRaw different from darktable or RapidRAW?**
All three are free. darktable offers detailed module-level control and a mature
color pipeline. RapidRAW's editing workflow inspired CalibRaw.
CalibRaw uses a native interface and GPU processing, with the same engine on desktop
and Android. It includes offline AI, creative effects such as depth-aware fog and
light rays, and Edit Replay videos.

**Does any of my data leave my device?**
No. Editing, AI masks, AI Remove and AI Denoise all run locally. CalibRaw only goes online to
download AI models or the ONNX Runtime, and only after you agree.

**Why is an export marked as AI-edited?**
The EU AI Act (Article 50) requires a machine-readable mark on photos an AI tool changed
substantially. When AI Remove fills a large part of the exported frame (one region of 2% or
more, or larger regions adding up to 3%), CalibRaw writes the IPTC field `DigitalSourceType`
with the value `compositeWithTrainedAlgorithmicMedia` into the export's XMP metadata, even with
Keep metadata off. Nothing visible is added. Small fixes such as dust spots (regions under 0.3%
of the frame) are not marked, and neither are Clone and Heal. The Remove and Export panels show
"Marked as AI-edited" when an export will carry the mark.

**Where does CalibRaw get the DCP profiles?**
On start, CalibRaw tries to automatically detect DCP files on your machine (windows, macOS only).
A DNG that holds a camera profile of its own offers it as Embedded Profile in the Profile list.

**Which cameras and files are supported?**
Anything LibRaw or Rawler supports, as well as JPEG, PNG and TIFF; see [Supported Formats](#supported-formats).

---

## Supported Formats

### RAW

CalibRaw uses **LibRaw (master at a9a14b1)** for broad camera compatibility, paired with **Rawler (0.8.0)** for DNG and JPEG-XL DNG streams. When LibRaw cannot open a camera RAW (for example a camera newer than its colour tables), CalibRaw retries it with Rawler. Together, they support RAW files from a wide range of camera models; check their maintained lists for specific compatibility.

Nikon HE/HE\* RAWs are not supported; see [Not supported](#not-supported).

Supported cameras: [LibRaw](https://www.libraw.org/supported-cameras) and [Rawler](https://github.com/dnglab/dnglab/blob/main/SUPPORTED_CAMERAS.md) (maintained by the dnglab project). Supported file extensions:

```text
.3fr   .ari   .arw   .bay   .bmq   .cap   .cine  .cr2   .cr3   .crw
.cs1   .dc2   .dcr   .dcs   .dng   .drf   .eip   .erf   .fff   .gpr
.iiq   .k25   .kc2   .kdc   .mdc   .mef   .mos   .mrw   .nef   .nefx
.nrw   .obm   .orf   .pef   .ptx   .pxn   .qtk   .raf   .raw   .rdc
.rw2   .rwl   .rwz   .sr2   .srf   .srw   .sti
```

### Rendered images

JPEG, PNG and rendered TIFF files are edited with the same tools. They open looking exactly as captured, with embedded ICC profiles, Display P3 and EXIF orientation honored:

```text
.jpg   .jpeg  .jpe   .png   .tif   .tiff
```

When a camera saves RAW+JPEG, the Library shows each pair once, as the RAW. Turn this off under **Sort & filter → RAW + JPEG**.

### Not supported

Nikon HE/HE\* RAW (intoPIX TicoRAW) and HEIC/HEIF (HEVC) use patent-licensed codecs, so no build of CalibRaw decodes them. The Library does not list HEIC/HEIF files, and opening a Nikon HE/HE\* file shows a notice. Save Nikon RAWs as lossless compressed or uncompressed instead.

---

## Architecture

CalibRaw is structured as a modular Rust workspace:

```text
CalibRaw/
├── crates/
│   ├── calibraw-core/  # Color transforms, decoders (LibRaw/Rawler), metadata, sidecars
│   ├── calibraw-gpu/   # wgpu pipelines, WGSL compute shaders, tiled renderer
│   ├── calibraw-ai/    # ONNX Runtime models (BiRefNet, SAM 2.1, LaMa, Greycard)
│   ├── calibraw-ui/    # egui/eframe interface for desktop and touch
│   ├── calibraw-cli/   # Headless batch export CLI tool
│   └── calibraw-ffi/   # Android JNI and NativeActivity bridge
└── android/            # Android Gradle packaging
```

The reusable UI design library, [Moduwu Design](https://github.com/Duecki1/Moduwu),
is fetched automatically by Cargo from a pinned GitHub commit. See
[Development](docs/DEVELOPMENT.md#design-library-setup) for design-library development.

### Headless CLI Export
Batch rendering can be run directly from the terminal:

```sh
calibraw-develop-export --input photo.ARW --output photo.jxl
```

---

## Building from Source

### Prerequisites
- **Rust Toolchain:** 1.95.0 or newer
- **System Dependencies:** `libclang`, `cmake`, `pkg-config`, and standard C/C++ build tools (for LibRaw and Lensfun)

### Desktop (Linux / Windows / macOS)

Cargo automatically downloads Moduwu Design from GitHub; no separate checkout
is required.

```sh
git clone https://github.com/Duecki1/CalibRaw.git
cd CalibRaw
cargo run -p calibraw-ui --bin calibraw --release
```

For Linux sandbox builds, see the [local Flatpak workflow](docs/FLATPAK.md)
for setup, debugging, installation, validation, and unpublished release staging.

### Android (APK)
```sh
rustup target add aarch64-linux-android
cargo install cargo-ndk --version 4.1.2 --locked
./gradlew assembleDebug
```

---

## Acknowledgments

CalibRaw's shaders and tools draw on work from these projects:

- **[darktable](https://www.darktable.org/)**: Bayer RCD, X-Trans Markesteijn, LCh highlight recovery, the opposed estimate and segmentation-based chroma of guided highlight recovery, and Sigmoid tone mapping logic.
- **[GIMP](https://www.gimp.org/) & [Ansel](https://ansel.photos/)**: Laplace inpainting foundations and color normalization references.
- **[LibRaw](https://github.com/LibRaw/LibRaw), [Rawler](https://github.com/dnglab/dnglab), & [Lensfun](https://github.com/lensfun/lensfun)**: RAW decoding, DNG metadata extraction, and lens profile databases.
- **[RapidRAW](https://github.com/CyberTimon/RapidRAW)**: Interface and workflow layout inspiration.
- **[halation-dctl](https://github.com/hotgluebanjo/halation-dctl)**: Blur and frequency-separation approach behind the Halation effect.

*See [Third-Party Notices](THIRD_PARTY_NOTICES.md) for complete licensing, attributions, and model sources.*

---

## License

CalibRaw is free software licensed under the **GNU General Public License v3.0 or later** ([GPL-3.0-or-later](COPYING)).
