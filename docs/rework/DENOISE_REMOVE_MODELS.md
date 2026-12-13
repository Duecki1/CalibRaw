# AI Denoise and Remove model comparison

13 December 2026 · Local ONNX inference on Linux

## What changed in Bayer denoise

The [RawNIND model contract](https://github.com/darktable-org/darktable-ai/blob/master/models/rawdenoise-nind/README.md)
and the pinned package's `rawdenoise-nind/config.json` specify
`wb_norm: none`. CalibRaw multiplied the input by daylight white balance
and divided it out after inference. The network is nonlinear, so this
changed channel ratios.

The model also needs a scalar gain correction. Averaging RGGB on input
and RGB on output gave green a different weight on each side. With
unbalanced sensor data, that raised brightness by about 10% on many of
the crops below. CalibRaw now picks the predicted channel at each
sensor site first, then matches the means of the two mosaics. A single
gain preserves the predicted colour ratios.

On the 384 × 384 `DSC00950.arw` crop through the actual CalibRaw job,
the mean sensor codes after subtracting black gave these ratios.

| Measurement | Source | Previous result | Corrected result |
|---|---:|---:|---:|
| Red / green | 0.3737 | 0.3850 | 0.3717 |
| Blue / green | 0.7250 | 0.7118 | 0.7232 |
| Mean code above black | 650.47 | 648.68 | 650.38 |

Only the Bayer AI parity reference changed. The linear X-Trans path
still matches its CPU reference exactly. Existing saved denoise results
keep their original pixels. To regenerate one on desktop, turn AI
Denoise off, let the edit save, close and reopen the photo, then turn
AI Denoise on.

## Denoise candidates

**Trial Greycard v19 first.** The 4.9 MB fast model came within 0.21 dB
of the 20.3 MB v20 model on the native crops at about a sixth of its
single-thread CPU cost. The [weight registry](https://github.com/jessolmstead/greycard/blob/master/crates/greycard-ai/src/registry.rs)
specifies GPL-3.0-or-later, matching CalibRaw. Its
[inference code](https://github.com/jessolmstead/greycard/blob/master/crates/greycard-ai/src/denoise.rs)
uses a per-channel noise estimate and a variance-stabilising transform.
CalibRaw already estimates shot and read noise, but the estimators differ.
Verify that substitution on high-ISO photos before choosing a default.
Greycard's separate X-Trans network takes a phase-aligned mosaic, so the
current linear RGB input would be wrong. Only Bayer was benchmarked here.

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

For large objects, the [FLUX.2 Klein 4B removal export](https://huggingface.co/crispin81/rapidone-gpu-remove)
is a candidate for a desktop trial. Both the [base model](https://huggingface.co/black-forest-labs/FLUX.2-klein-4B)
and the [removal adapter](https://huggingface.co/fal/flux-2-klein-4B-object-remove-lora)
specify Apache-2.0. The ONNX files total about 4.35 GB and require a VAE,
four sampling steps, quantised matrix multiplication and fused attention.
I did not benchmark this export.
[MAT's noncommercial licence](https://github.com/fenglinglwb/MAT/blob/main/LICENSE)
rules it out for general distribution with CalibRaw.

The [Moebius ONNX export](https://huggingface.co/Jannchie/moebius-inpaint-onnx)
lists MIT, while the current upstream [Moebius licence](https://github.com/hustvl/Moebius/blob/main/LICENSE)
explicitly covers converted weights and [PixelHacker](https://huggingface.co/hustvl/PixelHacker)
also lists HUSTVL 1.0. Verify the terms for the exact checkpoints before
relying on the export's label.
