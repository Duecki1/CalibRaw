# AI Denoise and Remove model comparison

13–14 December 2026 · Local ONNX inference on Linux

## Greycard integration

Greycard Fast is the default in Settings → AI → AI denoise quality.
Greycard Best is optional. Each package includes a Bayer network and
a separate X-Trans network. CalibRaw checks the archive and each ONNX
file against pinned SHA-256 digests. Both networks use the measured
shot and read noise of the photo. The stabilizer cancels white balance
when signal and noise scale together. The Bayer path keeps the predicted
sensor site for highlight recovery and demosaicing. The X-Trans path
stores camera RGB with white balance and lens shading applied once.

The CPU parity crops are now 504 × 504 to cross tile boundaries. On
`DSC00950.arw`, the black-subtracted channel means gave these ratios.

| Result | Red / green | Blue / green | Mean code above black |
|---|---:|---:|---:|
| Sensor | 0.3740 | 0.7240 | 655.96 |
| Fast | 0.3747 | 0.7230 | 655.79 |
| Best | 0.3732 | 0.7238 | 656.67 |

On the RTX 4070 Ti, WebGPU differed from CPU by at most one Bayer
code and 0.000122 in X-Trans camera RGB on the parity crops. Existing
saved edits still load their original pixels. Switching AI denoise off
and back on applies the selected quality to a previously saved edit. A
saved result records its model from result version 4 on, so switching
back on reuses it when it matches the selected quality.

## Previous Bayer colour shift

The [RawNIND model contract](https://github.com/darktable-org/darktable-ai/blob/master/models/rawdenoise-nind/README.md)
and the former package's `rawdenoise-nind/config.json` specify
`wb_norm: none`. CalibRaw multiplied the input by daylight white balance
and divided it out after inference. The network is nonlinear, so this
changed channel ratios.

The model also needs a scalar gain correction. Averaging RGGB on input
and RGB on output gave green a different weight on each side. With
unbalanced sensor data, that raised brightness by about 10% on many of
the crops below. The comparison fix picked the predicted channel at each
sensor site first, then matched the means of the two mosaics. A single
gain preserves the predicted colour ratios.

On the 384 × 384 `DSC00950.arw` crop through the actual CalibRaw job,
the mean sensor codes after subtracting black gave these ratios.

| Measurement | Source | Previous result | Corrected result |
|---|---:|---:|---:|
| Red / green | 0.3737 | 0.3850 | 0.3717 |
| Blue / green | 0.7250 | 0.7118 | 0.7232 |
| Mean code above black | 650.47 | 648.68 | 650.38 |

## Denoise candidates

The 4.9 MB Greycard v19 Bayer model came within 0.21 dB
of the 20.3 MB v20 model on the native crops at about a sixth of its
single-thread CPU cost. The [weight registry](https://github.com/jessolmstead/greycard/blob/master/crates/greycard-ai/src/registry.rs)
specifies GPL-3.0-or-later, matching CalibRaw. Its
[inference code](https://github.com/jessolmstead/greycard/blob/master/crates/greycard-ai/src/denoise.rs)
uses a per-channel noise estimate and a variance-stabilising transform.
CalibRaw already estimates shot and read noise, but the estimators differ.
Greycard's separate X-Trans network takes a phase-aligned mosaic, so the
old linear RGB input would be wrong. The comparison below covers Bayer.

[Okeinla 1.1](https://huggingface.co/AyedaOk/okeinla) takes the same
packed Bayer shape as RawNIND. The author specifies GPL-3.0-only for the
weights. Its colour results varied more between photos. The 117 MB
download covers Bayer alone.

### Measurements

These comparisons ran the FP32 ONNX files directly on CPU with ONNX
Runtime 1.32.0. They exclude the app's highlight protection, tile blending
and final rendering. Lower colour drift and higher recovery PSNR are better.

| Bayer model | Mean colour drift (stops) | Native recovery (dB) | Binned recovery (dB) | CPU seconds per tile |
|---|---:|---:|---:|---:|
| RawNIND with daylight gains | 0.0223 | 43.52 | 42.95 | 1.42 |
| RawNIND corrected | 0.0082 | 45.25 | 44.91 | 1.42 |
| Okeinla 1.1 | 0.0107 | 46.85 | 46.68 | 8.56 |
| Greycard v19 | 0.0041 | 49.98 | 51.37 | 1.54 |
| Greycard v20 | 0.0043 | 50.19 | 51.73 | 9.57 |

- Used one central RGGB-aligned 1024 × 1024 tile for each of 18 distinct
  Bayer photos in Demo1 (ARW, CR2, CR3, DNG, NEF, ORF and RW2). Normalised
  by per-site black and file white with rawpy. The old path uses rawpy's
  daylight gains relative to green as an approximation. Greycard uses
  the [Python port's noise fit and transform](https://github.com/agriggio/greycard-denoise-raw)
  on the tile. The other models use scalar gain matching.
- Scored the central 768 × 768 sensor sites after remosaicing. In each
  64 × 64 block, took the mean of each colour, pooled both greens and
  added 0.0005 to each mean to limit near-black sensitivity. Colour drift
  is the mean absolute change in log2(R/G) and log2(B/G). It improved
  on 17 of 18 crops with the fix. `DSC08360.arw` regressed from 0.0196
  to 0.0281 stops.
- Added independent Gaussian noise with variance `0.0005 × signal + 0.000004`
  and clipped to [0, 1]. Used NumPy's default generator with seed 42 in
  filename order. Scored PSNR against the original normalised sensor
  samples with a peak of 1. The source itself contains noise, so this
  favours preserving existing grain. There were no paired clean exposures.
- Repeated the noise experiment on the 16 photos large enough to extract
  3072 × 3072 pixels. Averaged 3 × 3 samples of each Bayer phase separately
  before adding noise. The noisy input averaged 43.86 dB against this
  smoother reference. Both Greycard models improved it on 15 of 16 photos,
  corrected RawNIND on 10. Averaging reduces fine detail as well as noise.
- CPU cost is median process time over three warm single-thread runs on
  a Ryzen 7 5700X3D, inference only. Both RawNIND paths use the same graph.
  Mobile and GPU costs remain unmeasured for the alternatives.

## Remove

**Keep Big-LaMa as the current default.** The most practical small
alternative, [MI-GAN](https://github.com/Picsart-AI-Research/MI-GAN),
has [MIT-licensed weights](https://github.com/Picsart-AI-Research/MI-GAN/blob/main/LICENSE-WEIGHTS).
The [28 MB ONNX pipeline](https://huggingface.co/andraniksargsyan/migan)
was faster, but Big-LaMa had higher masked-region PSNR on 29 of 30
cases. No Remove code or saved patches changed.

| Mask | Big-LaMa (dB) | MI-GAN v2 (dB) |
|---|---:|---:|
| Circle | 15.84 | 13.33 |
| Large ellipse | 15.07 | 13.17 |
| Diagonal stroke | 19.06 | 17.55 |
| All 30 cases | 16.66 | 14.69 |

Used 512 × 512 centre fits of ten demo JPEGs, Demo3.5's DSC01000,
Demo1's 1792086000687 and every third `*-preview2.jpg` in Demo2.5
in filename order up to eight files. Each received the same
three masks, a radius-65 circle at (260, 246), an ellipse with radii
99 and 163 at (210, 260), and a stroke within 15 vertical pixels of
`y = 130 + 0.55x` for `85 < x < 430`. Big-LaMa takes a binary hole mask
and normalised RGB. MI-GAN takes byte RGB and a mask with zero in the
hole. Measured RGB error only inside each hole against the hidden photo.
These are model pipeline comparisons. They exclude CalibRaw's grain
restoration, feathering and repeated passes. Reconstructing hidden pixels
does not measure whether an invented background looks plausible or
whether a particular object leaves a visible seam.

### Object fringes and specks

28 December 2026. Fills had covered exactly the selected pixels since the
seam blend. Around an object that left a rim of its blur and glow, and the
blend carried the rim's colours up to 16 pixels into the fill. Object
selections also leave specks of a few pixels beside the object, and each one
got a pass of its own.

**Fringe.** Selected one object with one stroke in nine photos (eight
Demo2.5 RAWs at 33 MP, Demo3.5's `DSC01000.jpg` at 20 MP), with the Low and
High object quality. Compared the local mean colour at each distance outside
the outline with that 44–56 pixels out. Where the outline ran along the
object, the steep part of the difference ended 5 to 6 pixels out for High and
6 to 12 for Low at 33 MP, and about 5 at 20 MP. Past that it followed the
background's own slope. In the other selections, the model had picked only
part of an object, so its outline has no fringe to measure.

Then filled with Big-LaMa at several growths. The rim is the largest mean
difference, in 8-bit sRGB levels, between the colours within 18 pixels of the
outline and a straight line between those 28–46 pixels inside and outside it.
Backgrounds without a rim score about 5 to 13.

| Selection | Exact | 0.1% | 0.2% | 0.25% | 0.3% |
|---|---:|---:|---:|---:|---:|
| Plush in rain, High | 24.0 | 13.4 | 11.9 | 11.9 | 11.3 |
| Plush in rain, Low | 41.0 | 22.6 | 15.5 | 14.1 | 12.5 |
| Plush in grass, High | 16.3 | 14.6 | 13.8 | – | 12.9 |
| Plush in grass, Low | 71.7 | 38.8 | 25.0 | 22.4 | 15.7 |
| Plush in flowers, High | 20.7 | – | 13.9 | – | – |
| Ship, High | 18.8 | – | 11.7 | 11.9 | 11.2 |
| Ship, Low | 22.2 | – | 10.0 | 10.1 | 9.5 |
| Pink train, High | 10.7 | – | 5.4 | – | – |
| Pink train, Low | 17.6 | – | 7.5 | – | – |
| Train in snow, High | 16.4 | – | 16.0 | – | 14.7 |

An added Object part now fills 0.25% of the photo's shorter edge beyond its
outline (12 pixels at 33 MP). The size follows Low's outlines. High needs
less: 0.1% already removed most of its rim in the rain photo. Whether the
pixels it gives up beyond that cost visible detail beside an object was not
tested. What the outline misses by more than 0.25% stays in the photo.

The fringe is filled only beside object pixels that are still selected, so a
part erased from the selection keeps its surroundings too. Brush strokes,
paths, radials and subtractions stay exactly as drawn. Whether an object is
thin enough for native-resolution tiles is judged without its fringe: a
bollard about 80 pixels wide took one downscaled pass (2.8 s) with the fringe
counted and smeared the fence behind it, and four native tiles (15.5 s)
without, which kept the rail and posts sharp.

**Specks.** The 18 selections had up to 16 specks. The ship at Medium took
five passes and 31 s, four of them for specks of at most 9 × 4 pixels. With
the fringe, the specks touch the ship, which leaves one pass and 7 s (debug
build, RTX 4070 Ti). Specks farther out, up to 64 pixels from a larger spot,
are filled in that spot's pass when they measure at most 16 pixels. A speck
gets no fringe of its own. A painted stroke's spots are meant, so they keep
passes of their own.

The limit comes from test specks filled in the downscaled pass of a disc and
in passes of their own, and compared with the hidden photo:

- Eight specks of 8 to 32 pixels beside a disc 800 pixels wide, on flowers
  and on rock: up to 16 pixels both were equally close. At 24 and 32 pixels
  the shared pass was softer on fine rock.
- Eighteen specks of 8, 12 and 16 pixels beside a disc 2,700 pixels wide, on
  flowers and on a train: seventeen looked the same at 3× zoom. One of 12
  pixels across a petal's edge was visibly softer in the shared pass. One
  pass took 7 to 9 s for disc and specks, against 16 to 22 s for the nine
  specks alone.

### FLUX.2 Klein 4B removal benchmark

**Keep Big-LaMa as the default.** At 512 × 512 it reconstructed the
hidden region more accurately on 28 of 30 cases against full-reference
FLUX and 29 of 30 against half-reference FLUX. It also had lower
inner-border error in every comparison. The full-reference FLUX model
was better at inventing complex details in one of the real object
removals below. Neither model reliably reconstructs a scene it cannot see.

| Model | Mask PSNR ↑ | Inner border MAE ↓ | Edge jump | Outside MAE | Warm median | Extra VRAM |
|---|---:|---:|---:|---:|---:|---:|
| Big-LaMa | 16.66 dB | 13.02 | 9.07 | 0.00 | 0.059 s | 849 MiB |
| FLUX, 256 px reference | 14.41 dB | 29.07 | 27.54 | 19.96 | 1.157 s | 8,724 MiB |
| FLUX, 512 px reference | 15.29 dB | 20.43 | 15.30 | 6.54 | 1.624 s | 7,536 MiB |

All three used Linux, RTX 4070 Ti and ONNX Runtime 1.32.0 with CUDA
and CPU fallback. cuDNN logged unsupported execution plans during
initialization, but all 90 jobs returned finite pixels. Timing is for
these provider settings only. Errors and jumps are in 8-bit RGB levels.

**Original FP16 export.** With CalibRaw’s ONNX Runtime 1.30.0 and
WebGPU plugin 0.4.0, Big-LaMa completed all 30 cases with a 0.242 s
warm median. Both FLUX reference sizes returned non-finite transformer
output on the first photo. A retry with graph optimizations and memory
patterns disabled also failed. The driver logged an NVVM compile failure
on the retry. The cause remains unconfirmed. The [CalibRaw conversion](../../packaging/models/flux_remove.py) promotes
transformer arithmetic to FP32 and separates projection rows without
changing the quantized weights. On the same WebGPU runtime, both output
sizes then produced finite images. Separating the projections reduced the
1024 peak from about 9.6 to 8.4 thousand MiB and gave an identical PNG
on the support example.

**Desktop choices.** Each FLUX pass generates an image the size of its
crop, rounded to 16px latent cells, from a reference of the same pixels at
the same size. Reference and result tokens share their positions. FLUX 512
plans native passes up to 512px like Big-LaMa, FLUX 1024 up to 1024px.
Only a larger crop is scaled down to fit. A native pass is not resampled.
Both use four Euler steps and deterministic Gaussian noise. Above 512px the
VAE runs on overlapping 512px tiles, which keeps it within WebGPU buffer
limits. On a discrete GPU with free memory for all three models, a Remove
job keeps them loaded through its passes. Otherwise each stage loads its
model alone. The [BFL demo](https://huggingface.co/spaces/black-forest-labs/FLUX.2-klein-4B/blob/main/app.py)
defaults to 1024px. Both sizes and Big-LaMa write only the original mask.
Context padding affects inference alone.

An earlier version encoded a 512px reference for both sizes and drew 4096
result tokens for FLUX 1024 even on a 512px crop. Its reference tokens
took the positions of the result's top-left quarter. On the three hand-masked
examples, 512 preserved alignment better, especially at the platform edge,
and the 1024 result could shift details within a selection. These
examples have not been repeated with matching sizes.

The shared compositor matches the edge in model sRGB before restoring
grain. It measures the difference between neighbouring background and
generated colours, then uses the Heal Laplace solver to carry that
offset up to 16 native pixels inward. A hard cut and the blended result
were compared on the same three JPEG crops for each model, before RAW
conversion and grain restoration. The mean absolute step across the
mask edge fell from 5.67–52.26 to 2.32–10.24 RGB levels across the nine
cases. No pixels outside the selection or beyond the inner band changed.
This corrects colour discontinuities but cannot realign misplaced objects.

The following methodology and scores describe the earlier reference-size
comparison, with output fixed at 512px.

Used the same 30 masks and 512 × 512 crops as the MI-GAN comparison.
The [per-case results](REMOVE_FLUX_BENCHMARK.csv) name each photo and mask.
The FLUX runs used the uploader’s five files and followed the
[RapidOne sampler](https://github.com/crispin81/RapidOne/blob/e0c186ccdc984596abf7e39dadabe233ca45ef7c/src-tauri/src/gpumax.rs).
I filled the mask with RGB 128, encoded a Lanczos-resized 256 × 256
reference or the full 512 × 512 reference, then ran four shifted Euler
steps with the fixed instruction. Initial noise was NumPy float32
standard normal with seed 42, drawn in channel-first order for each
case. The generator differs from RapidOne’s. All runs used the same
source pixels and included preprocessing and output transfer. Warm
medians exclude session load and the first case. VRAM is the peak
increase in total device memory sampled every 100 ms, so it is approximate.

The inner border is the first five pixels inside the hole, measured by
five erosions using four neighbours. The edge jump is the mean absolute
RGB step across adjacent pixels on opposite sides of the mask, using
the generated pixels inside and the original outside. An unedited image
averaged 9.12 levels on those edges. This measures the risk of a seam
before blending. No feathering, surrounding colour matching, automatic
mask growth or grain restoration was applied. FLUX regenerates the
entire canvas. Its outside-mask errors measure what would change if
the caller used the whole frame.

Three additional hand-masked trials tested object removal without
a known clean reference. These were excluded from the scores.

- On `DSC08110-preview2.jpg`, removing a vertical overhead support
  exposed the train and fence. Big-LaMa smeared the windows and railings.
  Full-reference FLUX reconstructed a much more convincing row of
  windows and a continuous fence.
- In the same photo, removing a yellow trackside sign left a faint
  vertical remnant with Big-LaMa. Full-reference FLUX cleared the sign.
  Half-reference FLUX also replaced the unmasked train with background
  and a small vehicle. Strict compositing would prevent that outside edit.
- On `DSC05111-preview2.jpg`, all three removed a person behind the
  platform barrier. The half-reference output distorted the train
  and platform markings outside the mask.

### FLUX.2 Klein 4B ONNX provenance

Checked on 14 December 2026. The [RapidOne conversion](https://huggingface.co/crispin81/rapidone-gpu-remove/tree/9de6e5f8e47825a06307dc0f8542d4cdc36bc54c)
by Chris Cork includes an Apache-2.0 licence, upstream credits and a
description of its changes. All five non-Mac inference files matched
the pinned revision’s SHA-256 digests. The download is 4,350,347,556
bytes, including the fixed prompt embedding.

- Black Forest Labs publishes [FLUX.2 Klein 4B](https://huggingface.co/black-forest-labs/FLUX.2-klein-4B/blob/e7b7dc27f91deacad38e78976d1f2b499d76a294/LICENSE.md)
  under Apache-2.0. Its [VAE configuration](https://huggingface.co/black-forest-labs/FLUX.2-klein-4B/blob/e7b7dc27f91deacad38e78976d1f2b499d76a294/vae/config.json)
  mentions FLUX.2-dev. To check the actual weights, compared the ONNX
  initializers to the [VAE distributed with Klein 4B](https://huggingface.co/black-forest-labs/FLUX.2-klein-4B/tree/e7b7dc27f91deacad38e78976d1f2b499d76a294/vae).
  All 108 encoder and 140 decoder initializers matched after FP16
  conversion, squeezing singleton axes and allowing matrix transposition.
  This check excludes folded constants and graph operations.
- [fal’s object removal adapter](https://huggingface.co/fal/flux-2-klein-4B-object-remove-lora/tree/0e3f58790356bf1319b263fc56b333c294b42ff7)
  is Apache-2.0. Its default safetensors file failed validation even
  with the published digest. Its header expects 76,039,072 bytes and the
  file contains 58,441,728. For the comparison I used the complete
  76,038,936-byte ComfyUI conversion from the same revision (SHA-256
  `dc197de62e174863f83fc4052465603f4389de7c3a78e17f3d41a1f6f11488ec`).
- I compared the first 64 rows of nine transformer matrices to
  [Klein 4B](https://huggingface.co/black-forest-labs/FLUX.2-klein-4B/tree/e7b7dc27f91deacad38e78976d1f2b499d76a294/transformer)
  plus fal’s low-rank updates. These include the two timestep projections,
  three modulation layers, image and text input projections, the first
  double block’s image query and single block 19’s output. After
  dequantizing 8-bit blocks where applicable, the least-squares adapter
  scale ranged from 0.9923 to 1.0004. Root mean squared residuals divided
  by the RMS of the base weights were 0.17–0.68% with the adapter and
  1.07–7.26% without it. This supports the uploader’s stated scale of 1.
  I did not reconstruct every layer or independently regenerate the
  fixed prompt embedding.

The uploader’s Apache-2.0 claim is consistent with the named upstream
releases and the weights checked. [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0)
permits changes and redistribution subject to its conditions. It is
[compatible with GPLv3](https://www.apache.org/licenses/GPL-compatibility.html).
CalibRaw is GPL-3.0-or-later. If distributing the conversion, preserve
the Apache licence, relevant upstream notices, credits and prominent
change notices, including the ONNX conversion and quantization. The
artifact folder `models/flux-remove-1` contains the five files, original
model card, and change notice. The mirror supplies the Apache licence.

### Other licence checks

[MAT's noncommercial licence](https://github.com/fenglinglwb/MAT/blob/main/LICENSE)
rules it out for general distribution with CalibRaw.

The [Moebius ONNX export](https://huggingface.co/Jannchie/moebius-inpaint-onnx)
lists MIT, while the current upstream [Moebius licence](https://github.com/hustvl/Moebius/blob/main/LICENSE)
explicitly covers converted weights and [PixelHacker](https://huggingface.co/hustvl/PixelHacker)
also lists HUSTVL 1.0. Verify the terms for the exact checkpoints before
relying on the export's label.
