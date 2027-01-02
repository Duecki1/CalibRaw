# Image quality fixes after 1.6.0

Review at `9644bcbf` with earlier measurements retained for comparison.

The evidence supports individual conclusions. Overall parity with
Lightroom, darktable or other editors remains unproven. Lightroom
was not run. The darktable comparisons below use real exports. Older
photo statistics, including the original 78-file survey, remain historical.
Items 22 and 23 report follow-up measurements on the working tree.

## Priority

Work from rank 1 down. The issue numbers stay fixed throughout the audit.
The ranking weighs the severity of the measured error and whether it
reaches the exported image. How often each issue occurs is largely unknown.

- **1–6** affect decoding or unedited output. Start with the lossy DNG
  overflow seen on a real photo, then the missing gain and exposure errors.
- **7–10** affect edits. Fix tonal reversals, then highlight colour
  and local haze artifacts.
- **11–15** cover preview and thumbnail errors, the X-Trans AI comparison
  and two slider decisions. Judge Highlights reach in issue 6
  with the ordered response from issue 14.
- **16** uses the reference render after the processing changes above.

| Rank | Issue | Item | Kind | Since | Observed effect or test input | Status |
| ---: | ---: | --- | --- | --- | --- | --- |
| 1 | 10 | Lossy DNGs get black and coloured dots in their brightest areas | defect, in rawler | ≤ 1.5.1 | when dither exceeds 65535 | fixed in CalibRaw |
| 2 | 17 | Required DNG gain ignored | defect | not dated | one stop on synthetic Bayer | fixed |
| 3 | 20 | Missing DNG BaselineExposure adds 1.25 EV | defect | fallback raised in `3646080b` | DNGs without the tag | fixed |
| 4 | 13 | Linear PNG treated as sRGB | defect | not dated | −1.22 EV at half light | fixed |
| 5 | 15 | Unedited sRGB round trips lose saturation | defect | not dated | saturated patches | fixed |
| 6 | 12 | Rendered TIFF ignores orientation | defect | not dated | sideways export for tag 6 | fixed |
| 7 | 14 | Highlights reverses a shallow ramp | defect | not dated | synthetic ramp | fixed, schema 9 |
| 8 | 3 | Color Grading Luminance reverses tones | defect | ≤ 1.5.1 | current failure measured on ramp with Global | fixed for schema 7 and later |
| 9 | 21 | LCh tints fully clipped areas when two channels tie | defect | not dated | synthetic clipped Bayer | fixed |
| 10 | 11 | Negative Dehaze greys large bright areas | defect | not checked | on a clipped neon sign, from −50 | fixed, schema 9 |
| 11 | 18 | Uneven fractional preview reduction | defect | not dated | fine repeating detail | fixed |
| 12 | 19 | Integer thumbnails average encoded light | defect | not dated | fine repeating detail | fixed |
| 13 | 16 | X-Trans AI denoise exceeds tolerance | investigate | `05343fcb` | reference predates Markesteijn | reference updated after crop review |
| 14 | 5 | Whites reaches the midtones | decision | ≤ 1.5.1 | yes | narrowed in schema 10 |
| 15 | 6 | Highlights reaches the midtones | decision | ≤ 1.5.1 | −0.995 EV median near grey on the boat JPEG | narrowed in schema 12 |
| 16 | 23 | Camera Match consistency and colour loss | improvement | previous fit | colour cast when as-shot gains are unavailable | per-photo selection, schema 13 |

### Closed or no change planned

| Issue | Item | Kind | Since | Observed effect or test input | Status |
| ---: | --- | --- | --- | --- | --- |
| 1 | One DNG changes colour overall between 1.5.1 and 1.6.0 | intended | 1.6.0 | yes, the whole image | resolved: a white balance fix |
| 2 | Color Mixer Saturation −100 leaves pale colours tinted | defect | ≤ 1.5.1 | yes, when a band is desaturated | fixed, schema 7 |
| 4 | sRGB output moves the hue of colours outside sRGB | refine | 1.6.0 | stage and LED light (as intended), saturated surfaces (slightly) | fixed |
| 7 | Negative Dehaze reverses the brightest tones | defect, minor | ≤ 1.5.1 | in bright skies at −100, not at −50 | fixed, schema 7 |
| 8 | Blacks reaches the midtones | intended | ≤ 1.5.1 | revisit only with issues 5 and 6 | no change |
| 9 | ~~Pale colours change hue in the default rendering~~ | measurement error | | no | dropped |
| 22 | [Color Mixer Hue loses range](https://github.com/Duecki1/CalibRaw/issues/235) | regression | 1.6.0 | yellow and green at ±200 | fixed, schema 8 |
| 24 | [Color Mixer Hue drags neighbouring colours along](https://github.com/Duecki1/CalibRaw/issues/247) | regression | 1.6.1 | skin turns magenta with Yellow below about −100 | fixed, schema 14 |

## Follow-up on ranks 1–5

The audit following the implementation notes describes earlier builds.
For local checks, use the
camera files and their existing sidecars in
`/run/media/duecki/Shutter_Chan/TestFiles/`. Write exports to a scratch
directory. The separate lossy sample is
`/data/Downloads/Bright-4k/Bright 4k.dng`.

The local folder contained 49 DNGs, all with BaselineExposure. Forty had
four optional pitch-two GainMaps, one had four required pitch-two maps
and eight had none. The missing-tag and pitch-one checks use synthetic
inputs. These counts describe the local collection only.

Checked with the development CLI on Linux, Vulkan, RTX 4070 Ti, NVIDIA
620.85.02. All RGB codes below are from 16-bit sRGB exports unless noted.

1. **Lossy DNG highlights (10).** CalibRaw detects tables that can overflow
   in rawler 0.8. For those files it decodes the original JPEG codes a second
   time and saturates wrapped samples only. The dependency is unchanged.
   In `Bright 4k.dng`, rawler returned 1,533 channels at JPEG code 255.
   The correction raised 754 wrapped channels in 730 pixels from 0–144 to
   65535. Every other decoded sample stayed identical. The independent
   imagecodecs JPEG decoder found 1,397 channels at 255. Of these, 685
   exported below 35000 before the fix and none after. The circular mean
   hue of pixels with OKLab chroma above 0.02 moved by less than 0.05°.
2. **Required DNG gains (17).** Rawler and LibRaw now use the same lens
   shading grid. Full-area single-plane maps and per-position Bayer maps
   multiply in file order. Unsupported optional operations can be skipped.
   Unsupported required layouts, including partial areas and RGB LinearRaw
   gains, stop development. A 2× common map, four equivalent Bayer maps
   and doubling the sensor code all produced 42834. The phone DNG starting
   with `20261024_152433` now gets its gains through LibRaw and retains its
   2186 × 2914 export size.
   Later change: required layouts no longer stop development, because that
   refused files 1.5.1 opened. `raw_loader/dng_stage2.rs` applies the DNG 1.6
   OpcodeList2 operations 7–13, including partial areas and LinearRaw. An
   operation it cannot apply is skipped and recorded, and the photo opens.
3. **DNG exposure (20).** An absent tag and explicit zero both gave 30456.
   With a +0.5 EV profile offset both gave 36594. An explicit +1.25 EV
   still gave 45838 without the offset. The fallback for other RAW formats
   is unchanged. Existing edits load as saved, so a manual correction for a
   previously missing tag may need adjustment.
4. **PNG colour (13).** Full images and thumbnails use supported full-range
   RGB cICP, then ICC, sRGB, gAMA/cHRM and finally assumed sRGB. Linear
   half-grey encoded as 48192 with cICP, gAMA or a matrix ICC profile.
   Tagged sRGB and untagged controls stayed at 32768. The 8-bit thumbnails
   gave 188 for the two linear chunks and 128 for the sRGB control.
5. **Developed colours (15).** Preview and export preserve colours inside
   the target gamut and gradually apply compression outside it. Native-size
   integer exports of developed photos also skip automatic output sharpening,
   including after edits. Resizing and scene rendering retain sharpening.
   All 4,096 colours in the 64 × 64 sRGB cube survived five cycles exactly.
   The larger fixture also matched exactly after a quarter turn. GPU preview
   readback of the cube differed from the export by at most one 8-bit level.

Eight render cases load synthetic images from `data/formats/image/`.
Re-blessing changed 105 of 153 existing goldens, all developed `scene`
cases including wide-gamut outputs. Existing camera-input goldens were
unchanged. With their saved sidecars, `2026-10-09_21-09-24.dng`,
`Monochrome/3247430364.dng` and `1D3A9830.cr3` exported byte-identically.

## Follow-up on ranks 6–11

These checks used the
Linux development build and Vulkan adapter above. The comparison build
includes the first five fixes, in particular the DNG exposure default and
the removal of automatic sharpening on native-size developed photos.

6. **Rendered TIFF orientation (12).** Apply IFD0 orientation once before
   any crop, mask or user rotation. All eight transforms matched the
   reference RGB16 pixels exactly. Integer and float thumbnails and library
   dimensions agreed for every transform. Tag 6 gave 128 × 192, with the
   coloured patch at top right. Metadata-preserving PNG and TIFF exports
   reported normal orientation. An extra saved quarter turn rotated this
   upright image again. Check older manual compensation for sideways TIFFs
   as the app cannot tell it apart from an intentional rotation. The
   untagged `karin_library_2_4-HDR-1.tif` with its sidecar was unchanged.
7. **Highlights (14).** Negative Highlights uses pixel luminance within
   the existing percentile range. Cap the gain magnitude at 0.54 times
   the width in stops before applying the slider. The maximum fall of this
   gain alone is 0.81 EV per EV. At −100 the one-stop PNG ramp went from
   a 0.1307 EV drop to none globally and under a full mask. The two
   reference codes are now 26740 and 28317. Quarter-, two- and five-stop
   ramps also stayed ordered. The Bayer ramp went from 0.171 EV to zero.
   On the slanted edge x = 289 went from 0.262 EV above the bright plateau
   to 0.057 EV below. Also checked the clouds in
   `amsterdam_moving_boat_1-CalibRaw.jpg`. Positive Highlights is unchanged.
8. **Grading Luminance (3).** Size the transition from the full difference
   between wheels before clamping. Global shifts the range but leaves that
   difference intact. On a 1024-column sRGB grey ramp from −8 to +2.4 EV
   relative to 0.18, the 36 combinations in the audit went from 13 reversals
   to zero, both globally and through a full mask. This corrects the
   schema 7 response in place. The original schema 6 response is retained.
9. **LCh ties (21).** The squared chroma norm guards division. At red or
   blue code 16382, 16383 and 16384, all three output channels now read
   41157. Partially clipped controls at 14383 stayed identical. The full
   and binned Bayer cases kept the blown side of the contour neutral.
   Existing LCh edits also get this correction.
10. **Added haze (11).** Above the dimmed veil, gradually reduce the
    influence of the local estimate as guide luminance approaches the
    airlight. The entire white square stayed at 65535 at −30, −50, −80
    and −100. The ramp stayed ordered. On the neon sign in
    `20261009_231516.dng`, compare x = 2377 and 2460 on row 600 of the
    3000 × 4000 export (zero-based). The difference fell from 0.176 EV
    at −50 and 0.450 EV at −100 to zero at both settings. Both points
    now match the unedited sign. Positive Dehaze and saved schema 6, 7
    and 8 examples were byte-identical to their prior renders.
11. **Fractional previews (18).** Share exact box overlap along both axes
    across display pixels, raster and binned proxies, clipping shares and
    values, demosaiced AI results and float thumbnails. At 3→2 the centred
    stripe gave ⅓ for both outputs (sRGB8 156). The intersection of two
    such stripes gave ⅑ (94). Mosaic binning and export resampling retain
    their existing filters.

Sidecars and presets require schema 9 only for new negative Highlights
or protected added haze. Older negative amounts retain their response
independently for each mask and for the photo. The new format fixture
checks both controls. Library metadata and thumbnail caches refresh on
the next read.

The 18 new render cases bring the total to 179. Re-blessing changed two
of the 161 existing references, `scene/tone` and `scene/tone-rgb`, by
at most one 16-bit code value.

## Follow-up on ranks 12–15

These checks used the same Linux machine and Vulkan adapter.

### 12. Integer thumbnails (19)

Average linear light over each pixel footprint, then encode for display.
The [sRGB transfer function](https://www.w3.org/TR/css-color-4/#predefined-sRGB)
gives code 188 for half light. The 2× black and white checkerboard now
gives 188 instead of 128 in the library and developed thumbnail paths.
The linear 16-bit PNG case alternates 0 and 32640, giving 137 after
averaging and encoding. The 3→2 stripe gives 156 in both pixels.

For JPEG and PNG the loader tabulates the input curves and applies
the linear colour matrix to the averages. This avoids a full-size float
copy. Thumbnails made before JPEG caching matched the sRGB output of
the same-size linear Develop proxy byte for byte on the checkerboards,
stripes, six colour-tag cases, `amsterdam_moving_boat_1-CalibRaw.jpg`
and `Screenshot_20261211_173308.png`. The latter two had a 256-pixel
long edge. Cache generations changed for embedded, rendered and developed
previews. Thumbnails 1.6 cached stay in use where this release renders
the photo alike apart from slight differences, such as this averaging
(`thumbnail_cache::rendered_as_in_1_6`). Only DNGs whose header shows a
decoding change, oriented TIFFs and PNGs render again. Of the 54 local
DNGs, `Bright 4k.dng` and the LibRaw-decoded `20261024_152433` qualify;
all seven local TIFFs are untagged.

For the same JPEG and PNG, three batches of eight calls to
`load_raw_thumbnail` at 256 pixels took 155–157 ms and 4.9–5.3 ms
respectively before, 70–72 ms and 2.7–2.8 ms after (upper median per
batch). These local timings include file decode. They exclude JPEG cache
writes and grid painting. The GPU checks ran concurrently.

### 13. X-Trans AI denoise (16)

Reproduced the old error on `Demo/Demo1/DSCF3284.raf`. The old pin
in `6f9cee65` predates the demosaic change in `05343fcb`. The
[RawNIND model description](https://github.com/darktable-org/darktable-ai/blob/master/models/rawdenoise-nind/README.md)
specifies linear Rec.2020 and mean matching for this model. With CPU
inference the 512² tile's mean across channels was 0.0123177 both before
inference and after gain matching. The 384² centre crop stayed finite.

Compared the input, previous reference and current output in linear
Rec.2020. Leaf edges softened. On the strongest 5% of input luminance
gradients the mean gradient fell from 0.0191 to 0.0165 (old reference
0.0178). In the lowest quarter the mean absolute four-neighbour
Laplacian fell from 0.00114 to 0.00057 (previously 0.00062). The 99.9th
percentile of horizontal changes in R−G and B−G was 0.0186 before
denoising, 0.0249 after and 0.0284 in the previous reference. These
are detail and colour checks on one crop without a clean reference.
They cannot establish overall denoising quality or diagnose a different
photo. There was no frame-wide white output.

Regenerated only `denoise-xtrans.png` and its SHA-256 pin. All 14 CPU AI
cases passed, including a bit-identical X-Trans rerun. The model,
processing and error limits are unchanged. The local golden depends on
the adapter used for demosaicing.

#### Separate defect in repeated X-Trans previews

The parity check above ends when the model returns its result. A second
problem occurs when the editor uses that result more than once. On
X-Trans the GPU keeps the AI-denoised camera RGB in highlight work A.
Texture and Clarity wrote their detail pyramid into the same texture.
The next RAW pass then read detail data as camera RGB. Cached Pixelate
blocks could overwrite part of the same source. The output stage now
uses the Markesteijn completion texture for those writes and the
corresponding reads. It is already allocated and free after demosaicing.

To reproduce, install the denoised crop above, render once, run Output
with Texture +35 on a full-coverage background mask, remove that edit
and dispatch RAW, Tone and Output again on the same pipeline. On the
384² Preview graph, mean green jumped from 36 to 200 in 8-bit output.
Clarity +35 gave 202. A neutral mask or Texture with denoise off left
the image stable. The fixed renders returned byte-identically to the
first frame at 384² and 240² in Preview and High. The edits themselves
still rendered identically to the previous first application. This
reproduction does not establish the cause of any particular missing RAW.
`pipelines_build_and_render_for_every_sensor_layout_and_quality` now
renders a denoised X-Trans graph with Texture +35 twice and requires
identical output. It fails with highlight work A as the output scratch.

### 14. Whites (5)

New Whites adjustments use a smooth two-stop rise ending at the 99.5th
percentile, limited to between +1.6 EV and diffuse white (1.0 linear)
relative to 0.18. This keeps the maximum scene gain at middle grey below
0.10 EV. Both directions use the same weight. When negative Highlights
and Whites overlap, limit their combined fall to 0.95 EV per EV for the
new responses. A combined −100 check caught a 0.0093 EV reversal on
the −1 to +2.2 EV ramp before this limit.

In the parity scene at row 24, Whites ±100 moved middle grey by 0 EV.
At +1 EV the changes were +0.163 and −0.051 EV. At +2 EV they were
+0.474 and −0.257 EV. The full positive mask matched the global ramp.
Five 1025-column sRGB PNG ramps (−8 to +2.4, −6 to +0.3, −0.5 to
+0.5, −1 to +2.2 and +1 to +2.4 EV) stayed ordered at either extreme
and with both controls at −100. The largest absolute middle-grey change
on the four ramps containing it was 0.084 EV or less for Whites alone.

On `amsterdam_moving_boat_1-CalibRaw.jpg`, sample every third row and
column of the 3896 × 2616 sRGB exports. Among 15,777 samples within
0.1 EV of middle grey in the unedited export, the median shift at +100
fell from +0.771 to +0.058 EV. At −100 it went from −0.300 to −0.018 EV.
Among 22,020 samples above +1.5 EV, the corresponding changes were
+0.637 to +0.861 EV and −0.300 to −0.298 EV. The unedited export was
byte-identical.

The 0.15 EV target is a CalibRaw design choice. No matched Lightroom
exports were available. Nonzero Whites in sidecars and presets through
schema 9 keep their old response per photo and per mask. New Whites
edits require schema 10. The schema 9 sample with global and masked
Whites exported byte-identically before and after the change.

The six new cases bring render parity to 185. All 179 previous reference
images were unchanged.

### 15. Highlights (6)

New Highlights edits retain the scene percentile range where it already
selects bright tones. On a dark scene the upper end is at least +1 EV
relative to 18% grey. The lower end places grey at most one fifth of the
way through the smoothstep. This bounds the scene gain at grey to +0.104
or −0.141 EV at full slider travel. For positive Highlights the pixel's
own luminance also limits the guide weight at a bright edge. Negative
Highlights uses the ordered response from rank 7.

Lightroom assigns Highlights to bright regions below the white-point
region. Darktable's tone equalizer offers shadow/highlight compression
presets centered on middle grey. With darktable 5.6.2 on CPU, toggling
its “compress shadows/highlights | EIGF | soft” preset moved middle grey
by −0.194 EV and a patch two stops above by −0.445 EV. This used a
16-bit linear gAMA PNG ramp from −8 to +2.4 EV and a 16-bit sRGB export.
The CalibRaw bound is a design choice. Lightroom contributed the control
description only. [Lightroom tone control procedure](https://helpx.adobe.com/lightroom-classic/desktop/help/tone-control-adjustment.html)
and [darktable tone equalizer](https://docs.darktable.org/usermanual/5.6/en/module-reference/processing-modules/tone-equalizer/).

On `amsterdam_moving_boat_1-CalibRaw.jpg`, sample every third row and
column. Group samples by unedited linear sRGB luminance within 0.1 EV
of each level. The table gives median shifts in the 16-bit export, in EV.

| Highlights | Middle grey, before | Middle grey, after | +1 EV, after | +2 EV, after |
| --- | ---: | ---: | ---: | ---: |
| −100 | −0.995 | −0.100 | −0.832 | −1.132 |
| +100 | +0.701 | +0.039 | +0.698 | +0.492 |

On the camera PEF of the same scene the new shifts near middle grey
were −0.153 and +0.094 EV in the final display rendering. On the wide
sRGB parity ramp, at +1 EV, Highlights −100 gave −0.740 EV and Whites
−100 gave −0.074 EV. Highlights still reaches the bright tones below
Whites. Both signs of Highlights and the combined Highlights/Whites −100
kept all five ramps from rank 14 ordered on their centre rows. The
full-coverage negative mask matched the global wide ramp byte for byte.

Sidecars and presets through schema 11 retain each active Highlights
response independently on the photo and its masks. New active Highlights
edits require schema 12. With schema 11 sidecars at −100 and +100,
the wide ramp and boat JPEG matched their pre-change exports at every
16-bit channel. The four new render cases cover both signs, a full mask
and combined negative Highlights and Whites on the shallow ramp. All
186 previous local render references retained their SHA-256 digests.

## Current audit at `9644bcbf`

The original review measured v1.5.1 and 1.6.0 at `eab76329`, with a
[second check](#second-check) at `f3ffc202`. This section reports fresh
checks. See also the [pipeline evidence](#pipeline-evidence) for the
limits of each conclusion.

### Recheck of the original list

The fresh measurements below use the production GPU export on Linux,
Vulkan, RTX 4070 Ti, NVIDIA 620.85.02. For the parity scene I compiled
the existing `crates/calibraw-gpu/tests/render_parity.rs` unchanged with
scratch data and output directories. Its `scene` input is 288 × 192.
Use a case of the form
`{"schema_version":7,"edits":{"exposure":{"whites":100}}}`,
changing only the named values and schema. The 73 additional exports
are measurements, separate from the 151 existing regression cases.
Eight further binned Bayer probes are described under pipeline evidence.

Read row 24 of each 16-bit PNG. Undo the sRGB transfer, form
Y = 0.2126 R + 0.7152 G + 0.0722 B, then take log₂ Y. The input EV
is (x + 0.5)/24 − 8 relative to 0.18. Interpolate the difference from
default in EV at the stated stops. For reversals use the maximum of
the running peak minus the current value, including intermediate pixels.

| Item | Current observation | Conclusion |
| --- | --- | --- |
| 1 | Original white point and matrix give gains within 0.000054 of unity, detailed below. | Keep the AsShotWhiteXY correction. |
| 2 | All eight `hsl_saturation` values −100, maximum OKLab chroma over all 55,296 pixels 0.01482 at schema 6 and 0.0000091 at schema 7. Global −100 gives 0.0000081. | The residual tint is gone at the precision tested. Keep the legacy branch for old edits. |
| 3 | Shadows +100, Midtones −100, Global 0. At Blending 0/25/50/75/100 the schema 6 drops were 2.072/1.588/1.149/0.762/0.434 EV. Schema 7 had zero drops, minimum slope 0.249 over x = 0…234. | Fixed for the original pair. [Global reopens it](#reopened-at-9644bcbf-with-global-luminance). |
| 4 | Both `compress_display_distances_srgb` and `compress_gamut_distances` now use one factor f. For maximum M each output is M − f(M − channel). The maximum stays M and all channel differences scale by f. | The independent-channel distortion is removed. This proves direction in linear RGB for this step only. It guarantees neither constant OKLab hue nor identity near the boundary. See 15. |
| 5 | Whites +100 gives +0.253 EV at −4, +0.929 at grey, +0.917 at +1. Whites −100 gives −0.294 at grey. | Broad reach confirmed. The suggested 0.15 EV is a design target. |
| 6 | Highlights −100 gives 0 at −1, −0.142 EV at grey, −0.821 at +1 and −1.338 at +2. At +100 the corresponding values are 0, +0.105, +0.608 and +0.474. | Mild at grey on this scene. The claim that all shadows are untouched does not generalise across histograms. See 14. |
| 7 | Exposure −3, Dehaze −100. Schema 6 drops 0.00521 EV between x = 270 and 273, schema 7 gives no drop. At −50 both images match exactly. | The original parity ramp passes. Spatial variation remains in 11. |
| 8 | Blacks −100 gives −1.133 EV at −1 and −0.643 at grey. +100 gives +0.050 at grey. Both ramps are ordered. | Consistent with the stated toe design. No evidence here for retuning it. |
| 9 | Sample the twelve pale patch centres (12 + 24k, 84) in `scene/default.png`. Reconstruct `hue_color(k/12, 0.35, 0.25)` in float64. Use the decimal coefficients of `common.wgsl::REC2020_TO_SRGB` on the reference and `color.wgsl::linear_srgb_to_oklab` on both linear sRGB values. Mean absolute circular hue error is 0.0015°, maximum 0.00498° at k = 7. Omitting the Rec.2020 conversion gives 7.85° mean. | The original conversion error is independently reproduced. Keep this closed. |
| 10 | Original file, decoder arithmetic and independent JPEG comparison agree on the failure, with narrower trigger conditions below. | Open. |
| 11 | Flat white surrounded by yellow darkens more at its centre than at its edge. | Open under the current response. |

[Adobe's Lightroom Classic guide](https://helpx.adobe.com/lightroom-classic/desktop/process-and-develop-photos/image-tone-color.html)
describes the white and black clipping points and bright and dark regions.
It supplies no fixed percentile boundaries or EV response for these sliders.
The [ACES gamut compression specification](https://docs.acescentral.com/rgc/specification/)
explains the neutral-axis distance used in 4. CalibRaw changes the curve
and shares the scale. The 0.02 ΔE_OK threshold below is a screening
convention from [CSS Color 4](https://www.w3.org/TR/2026/CRD-css-color-4-20260728/).
Spatial structure, brightness, viewing conditions and patch size matter.

### Independent Bayer and darktable measurements

The camera-independent inputs here are uncompressed RGGB DNGs, 16-bit
storage, black 0, white 16383, AsShotNeutral (1,1,1), illuminant D50,
ColorMatrix1 rows (3.1339,−1.6169,−0.4906), (−0.9788,1.9161,0.0335),
(0.0719,−0.2290,1.4052). No lens or camera-specific profile. Compare
`calibraw-develop-export --input FILE --output OUT.png` against
`darktable-cli FILE OUT.png --apply-custom-presets 0 --icc-type sRGB`
using a clean darktable 5.6.2 configuration, CPU, no sidecar. CalibRaw
wrote 16-bit PNG and darktable 8-bit. Default tones differ, so use each
render's own plateaus. This compares complete default pipelines and
includes their different quantisation. The first inputs omit
BaselineExposure. Item 20 shows why the explicit-zero control matters.

- **Uniform fields.** 288 × 192, every photosite 3000, then repeat
  with RGGB levels (6000,3000,3000,1200). Every output pixel including
  the corners matched the centre in both applications. CalibRaw gave
  (45838,45838,45838) and (57972,44185,32126). darktable gave
  (155,155,155) and (209,156,108). This rules out a border tint in
  this export test, without establishing absolute colour accuracy.
- **Slanted edge.** 576 × 384, distance d = x − 288 − 0.1(y − 192),
  sample `round(1500 + 7000 Φ(d/0.85))` with Φ the normal CDF.
  Centre the 0.1-pixel bins on multiples of 0.1. Use the integer index
  `i = 10(x − 288) − (y − 192)` to avoid floating-point boundary errors.
  For each i from −100 to 100, average linear luminance over rows 16…367
  at that index. Scale the left and right plateaus to 0 and 1 using the
  median luminance of the first and last 100 columns respectively.
  Width is 0.1 px times the number of bin means strictly between 0.1
  and 0.9. Undershoot is the distance of the lowest mean below zero as
  a percentage of the step. The input Gaussian predicts 2.18 px
  horizontally. Smaller widths can come from sharpening.
- **Noise.** Same dimensions, code 3000 plus independent Gaussian
  noise σ = 75 codes, NumPy `default_rng(42)`, rounded row-major.
  Measure standard deviation of log₂ Y and RMS OKLab chroma over
  the entire frame. This tests a neutral field with known noise,
  without a real camera noise profile.

| Pipeline | Edge width | Largest undershoot of step | Noise, EV | RMS chroma |
| --- | ---: | ---: | ---: | ---: |
| CalibRaw, Sharpen and both denoisers 0 | 2.1 px | 0.004% | 0.02434 | 0.00230 |
| CalibRaw default | 1.8 px | 0.168% | 0.02890 | 0.00230 |
| CalibRaw, both denoisers 80 | 1.8 px | 0.755% | 0.01426 | 0.00024 |
| darktable default | 2.1 px | 0% | 0.02912 | 0.00262 |

The default edge had no bright overshoot. Denoising at 80 reduced noise
on the flat input and increased undershoot on the edge. The two defaults
are close on noise **only for this exposure setup**.

Repeating with explicit BaselineExposure 0 left all three CalibRaw
edge widths unchanged. In table order, undershoot became 0.002%,
0.057% and 0.330%, and noise became 0.03652, **0.04341** and 0.02127 EV.
Default RMS chroma was 0.00251. darktable's default results remained
unchanged. A comparison of output noise without controlling the local
tone slope is particularly sensitive to item 20. The Highlights −100
reversal in 14 persisted at 0.171 EV, and the rim grew to 0.262 EV.

A lower number on one synthetic input cannot establish a better
demosaicer. [darktable's capture sharpening guide](https://docs.darktable.org/usermanual/development/en/darktable_user_manual.pdf#page=140)
also calls out noise amplification. Compare fine coloured fabric, foliage,
star fields and skin at matched tone and detail before changing defaults.

### Decoder checks

- **1 remains resolved for this file.** Re-read the original 674 × 1201
  `Bright 4k.dng`. The root IFD has AsShotWhiteXY (0.3457, 0.3585),
  ColorMatrix1, no second matrix and no AsShotNeutral. Multiplying
  (x/y, 1, (1−x−y)/y) by that matrix gives (1.000038, 0.999985, 1.000028).
  Green-normalised inverse gains are (0.999947, 1, 0.999957). The
  `rawler_loader.rs` AsShotWhiteXY branch still calls `xy_white_balance`.
  This checks the neutral target independently of the appearance of the water.
- **10 is still open.** The first SubIFD has compression 34892 and the
  stated table tail. Cargo.lock pins rawler 0.8.0. Its
  [integer decoder](https://docs.rs/crate/rawler/0.8.0/source/src/decoders/mod.rs)
  calls `apply_linearization` after cropping. In
  [bits.rs](https://docs.rs/crate/rawler/0.8.0/source/src/bits.rs) the
  exact final code is `65389 + ((583*r + 1024) >> 12)` before narrowing.
  Enumerating r = 0…2047 gives 1,016 overflowing states and a maximum of
  65,680. This is a count of low-bit states, not a probability model for
  image pixels. A flat tail or a last step of 1, 2 or 3 ending at 65,535
  never overflows in this calculation.

  The file check used a second JPEG decoder (imagecodecs) on the raw
  tile and replayed rawler's row seed and recurrence. Of 1,397 channels
  at code 255, 686 in 661 pixels predict overflow. At those channels
  the median in an actual default CalibRaw export was 15,474.5/65,535,
  versus 57,324/65,535 for the others at 255. In darktable 5.6.2 the
  corresponding medians were 239 and 242 out of 255. The earlier 666
  was a decoded-raster measurement. The independent decoder may round
  differently. The five-pixel discrepancy remains unexplained.
  [Adobe DNG specification and SDK](https://www.adobe.com/support/downloads/dng/dng_sdk.html)
  describe the table and the camera white used for 1 and 10.

### 11. Added haze still darkens a flat white centre

Reproduced independently without a camera profile. In a 512 × 512 RGB16
sRGB PNG set the background to (11000,11000,11000), the central 256 × 256
square to (65535,65535,4000) and the central 128 × 128 square to white.
Export through `calibraw-develop-export` to sRGB PNG, changing only
`--adjust dehaze=…`. At y = 256 compare x = 192 and 256, zero-based.

| Dehaze | First white pixel | Centre | Centre minus edge in linear light |
| --- | ---: | ---: | ---: |
| 0 | 65535 | 65535 | 0 EV |
| −50 | 56151 | 54112 | −0.120 EV |
| −100 | 47854 | 43341 | −0.318 EV |

All three channels agree. Here the rim is narrow. This confirms the
spatial defect independently of the earlier neon photo. The magnitude
depends on the surround. In `haze.wgsl::apply_dehaze` the veil is shared
but the multiplier on RGB minus veil depends on the local estimate.
Ordering samples along one guide line cannot enforce equal output at two
positions with different estimates. [He, chapter 3](https://people.csail.mit.edu/kaiming/publications/thesis.pdf#page=63)
describes the white-surface failure of the prior. Its role on the original
photo remains an inference. Use the flat square and the ordered ramp together when evaluating
a fix.

### 12. Rendered TIFF orientation is lost on export

A 192 × 128 RGB16 TIFF with tag 274 = 6 and a 40 × 32 coloured patch
in the stored top left exported at 192 × 128 with the patch still at top
left. [TIFF 6.0, Orientation](https://printtechnologies.org/standards/files/tiff-v6.pdf#page=36)
requires the first row at the right and first column at the top. The upright
PNG should be 128 × 192 with the patch at top right. A fresh darktable
5.6.2 export gave exactly that geometry. Repeating the CalibRaw export
with orientations 2, 3, 4, 5, 7 and 8 gave the same pixel array as 6
in all six cases.

`tiff_loader.rs::decode_tiff` calls `reader.decode()` without applying
orientation. `load_raster_tiff_dimensions` also needs to agree with the
oriented raster. Read and apply all eight transforms once, including
mirrors, before establishing crop and mask coordinates. Check thumbnails,
cached dimensions, output metadata and existing sidecars that may already
rotate the stored raster. This check covers rendered TIFF, separate from
the DNG path.

### 13. Linear PNG mid-grey opens over a stop too dark

Three otherwise identical 192 × 128 RGB16 PNGs contained grey code 32768.
One had no colour chunks, one only gAMA = 100000 and one only cICP =
(1,8,0,1), meaning BT.709 primaries, linear transfer, RGB, full range.
All three exported **32768** through the unedited CLI. Linear 32768/65535
should encode to about **48192** in sRGB. Decoding the actual result
gives 0.214 instead of 0.500, an error of −1.22 EV.
[PNG 3, §§11.3.2 and 13.13](https://www.w3.org/TR/png-3/) defines the
chunk meanings and precedence. darktable gave 188/255 for all three,
including the untagged control. The transfer equation supplies the
reference here.

`rendered_loader.rs::decode_with_image` selects ICC or assumes sRGB.
Use the highest supported colour information, including cICP and the
gAMA/cHRM pair where present, for both full images and thumbnails. Retain
the untagged fallback. Check against an explicitly sRGB-tagged control
and the same linear ramp with a matrix ICC profile. The defect is silent
misinterpretation of tagged data. No claim about every PNG decoder's
conformance follows from optional chunk support.

### 14. Highlights reverses a low-contrast ramp

This is separate from the reach decision in item 6. Write a 1024 × 96
RGB16 PNG with identical rows. At column x the linear grey is
`0.18 × 2^(x/1023 − 0.5)`, encoded as sRGB and rounded to the nearest
16-bit code. Export with only Highlights changed. At y = 48, compare
each output to the brightest earlier output in log₂ linear luminance.

| Highlights | −50 | −70 | −80 | −90 | −100 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Largest drop, EV | 0 | 0 | 0.0018 | 0.0529 | 0.1307 |

At −100, x = 277 and 1010 go from **28067 < 35349** to
**26014 > 24917**. The wider parity ramp hides this. In
`tonemap.wgsl::apply_local_basic_tone_controls` the width W of the
smoothstep is p95 − p50 + 1.05 EV. At −100 the maximum fall in gain is
1.35 × 1.5 / W per guide EV. For a guide tracking a one-stop ramp,
W ≈ 1.50 and this exceeds one. The guide is spatially filtered, so this
derivative explains the risk and the export establishes the reversal.
Bound the fall for narrow spans. Check global and masked variants, wider
ramps and real fog or low-contrast skies before choosing the response.

The 576 × 384 Bayer DNG with sensor code
`round(16383 × 0.18 × 2^(x/575 − 0.5))` also reversed by 0.184 EV
at −100 (row 192, x = 150 → 564), zero at default. On the slanted edge
above, the same control put x = 289 **0.168 EV above** the bright
plateau at x = 500 on row 192. The default had no such bright rim.
Check that edge separately because the guide there departs from the
pixel luminance.

### 15. Unedited sRGB photos lose saturated colours on each export

`rendered_loader.rs` promises an unchanged appearance for a developed
photo. Export a 128 × 128 sRGB-tagged RGB16 PNG filled with (0,0,65535)
without an edit. Every pixel became **(9730,11877,63929)**, ΔE_OK 0.0458.
darktable 5.6.2 kept (0,0,255) at 8 bits on the same input. A neutral
control, all 1,024 grey codes 64x, x = 0…1023, survived exactly.

On a 64 × 64 RGB cube (each channel 0, 4369, …, 65535, blue varying
fastest), 110 of 4,096 colours moved by more than 0.02 in one cycle.
The tagged and untagged inputs gave identical first exports. Reopening
and exporting the untagged input's successive PNG outputs gave 739
above 0.02 relative to the original by cycle five, maximum 0.0857.
This is cumulative and visible on flat fields, independent of edge filters.

The two soft knees in `color_profile.rs` and `color.wgsl` begin **inside**
the target gamut. The distance function alone starts acting when the
weakest linear channel falls below 10% of the strongest. The common
scale in item 4 works as designed, but neither knee is an identity
transform on the sRGB cube. Preserve already-developed, unmodified
same-space colours. Check a smooth transition when edits take them out
of gamut, preview versus export agreement and the original neon RAWs.
Simply removing the scene rendering's protection would risk item 4.

### 16. X-Trans AI denoise differs from its pinned output

`calibraw-ai/tests/parity.rs::denoise_xtrans` failed in the full CPU
inference run and alone with the same errors. The 384² centre crop of
`Demo1/DSCF3284.raf` gave mean absolute linear RGB error 0.000363
(limit 0.0002), maximum 0.0825 (limit 0.02). The input and golden hash
checks passed. The other 13 ignored AI cases passed, including bit-identical
Bayer denoise. Run with `CALIBRAW_PARITY_PHOTOS` pointing to Demo and
`cargo test --locked -p calibraw-ai --test parity -- --ignored --nocapture`.

The golden hash dates to `6f9cee65`. Two archived builds on the same
4070 Ti and CPU runtime isolate the change. The parent `95bf3ec1`
passed (mean 0.00000414, max 0.00659). The Markesteijn replacement
`05343fcb` failed (0.000392, 0.0837). Only core, GPU and AI were
built in these scratch workspaces, omitting the historical UI dependency
and using system Lensfun 0.3.4. The change predates the current release.
This identifies a stale comparison across algorithms, without showing
that the new denoised photo looks worse. `models/denoise/inference.rs::infer_linear` demosaics on the
GPU even for CPU inference, transforms into Rec.2020, runs the model
and matches gain. The test notes adapter dependence. Inspect the same crop before
inference and after gain matching for detail loss, false colour and noise
before considering a new golden.

### 17. DNG drops a required full-plane gain map

On the flat Bayer DNG described above, put a constant 2× GainMap in
OpcodeList2 (tag 51009). Use opcode 9, version 1.3, flags 0, plane 0,
one plane, full image bounds, both pitches 1, 2 × 2 grid, spacing 1,
origin 0 and one map plane. The DNG backward version is 1.3. Give a
second copy four equivalent maps with pitch 2 on both axes, one for
each (top,left) in {0,1}². All measured PNGs were uniform.

| Sensor code | Correction | Output code per channel |
| ---: | --- | ---: |
| 3000 | None | 45838 |
| 3000 | One map, pitch 1 | **45838** |
| 3000 | Four maps, pitch 2 | 55775 |
| 6000 | None | 55775 |

The first map loses one stop **before** the tone curve. The other
layout matches the doubled sensor control exactly. The log says the
map does not cover one Bayer position and decoding continues without
it. This is a limitation of the supported layout, independent of the
decoder overflow in item 10. [DNG 1.6, chapter 6](https://paulbourke.org/dataformats/dng/dng_spec_1_6_0_0.pdf#page=89)
defines the optional flag and [GainMap](https://paulbourke.org/dataformats/dng/dng_spec_1_6_0_0.pdf#page=99)
permits pitch 1. `raw_loader/dng_opcodes.rs` discards version and flags.
`rawler_loader/gain_map.rs` accepts four disjoint Bayer positions only.
Handle common-plane gains, preserve opcode order and distinguish
optional operations from required ones. Where a required operation
cannot be honoured, surface that limitation before publishing the image.
Actual prevalence in camera files remains unmeasured.

### 18. Preview reductions give unequal weight to source pixels

A direct counterexample for `processing/display_downscale.rs::partition`
is repeating black, white, black at a 3→2 reduction, for example 6000
columns → 4000. Boundaries floor to 0, 1, 3. Averaging the full pixels
in each interval yields linear (0, ½), encoded (0,188) in 8-bit sRGB.
The output mean is ¼ instead of ⅓. Shifting the white stripe to the first
column gives (1,0) and mean ½. Exact box integration splits the middle
pixel equally and returns (⅓,⅓), codes (156,156), for the first phase.

This is arithmetic on the implementation, before the screen sampler.
`app/full_resolution.rs::render_full_resolution` calls it. The same
floor partition occurs in `processing/proxy.rs::average_rgb_region_of`
and `thumbnail_cache.rs::area_average_f32`. Check fractional coverage
in both axes for raster, clipping and denoised planes together. The
per-colour mosaic binning and Lanczos export use different kernels.
No claim of a measured screen artifact on a specific photo.

### 19. Integer thumbnails average encoded light

With an equal black/white checkerboard reduced 2× in each direction,
`GpuOutputSnapshot::read_thumbnail_blocking` takes RGBA8 through
`thumbnail_cache::downscale_to_fit` and
[image 0.25.10's thumbnail operation](https://docs.rs/image/0.25.10/image/enum.DynamicImage.html#method.thumbnail_exact).
The locked `thumbnail_sample_block` computes (510 + 2) / 4 = 128
for every grey channel. That displays at 0.216 linear. Averaging linear
light gives 0.5, or 188. This persists across a whole patch even at an
integer ratio where item 18 does not occur. Rendered JPEG and PNG
thumbnails also shrink before colour conversion in `rendered_loader.rs`.
This is a numerical counterexample to the comment that the difference
is invisible. Measure the library cost of decoding the transfer before
averaging and compare grid thumbnails with Develop at the same size.

### 20. Missing DNG BaselineExposure differs from explicit zero

[DNG 1.4, BaselineExposure](https://www.kronometric.org/phot/processing/DNG/dng_spec_1.4.0.0.pdf#page=38)
and [DNG 1.6, pp. 34–35](https://paulbourke.org/dataformats/dng/dng_spec_1_6_0_0.pdf#page=34)
define zero as the default for tag 50730. Make three copies of the
uniform Bayer field at sensor code 3000. Change only this IFD 0 tag.

| BaselineExposure (SRATIONAL) | CalibRaw RGB16 grey | darktable 5.6.2 RGB8 grey |
| --- | ---: | ---: |
| Absent | **45838** | 155 |
| 0/4 | **30456** | 155 |
| 5/4 | 45838 | 155 |

The missing tag selects exactly the +1.25 EV result. That is the
difference **before** rendering. All pixels were uniform. darktable
also ignored the positive control in this setup, so its output cannot
establish the correct absolute brightness. The equivalence of missing
and zero follows from the file format.

`raw_loader/rawler_loader.rs::from_dng` passes the absence through as
`None`. In `raw_loader/libraw_loader.rs::resolve_default_exposure_ev`
the shared fallback adds 1.25 before applying the profile offset and
clamping to ±5 EV. Resolve the DNG default at the format boundary.
Keep the decision about undetermined exposure in other RAW formats
separate. Check existing edits, profile offsets and monochrome DNGs
before changing the response. The prevalence of missing tags in
camera DNGs remains unknown. Commit `3646080b` raised the shared
fallback from 0.25 to 1.25 EV. The discrepancy already existed before
that increase.

### 21. LCh reconstruction tints clipped highlights at an exact channel tie

Use the 288 × 192 Bayer DNG with BaselineExposure 0 and AsShotNeutral
(1,1,½). Set both greens and blue to 16383, vary only red, set Exposure
−2 EV to see into the highlights, reconstruction strength and clip 1,
sharpening and denoise off. Every pixel matched the indicated RGB16.

| Red sensor code | Lch | InpaintOpposed |
| ---: | --- | --- |
| 16382 | (41157,41157,41157) | (48118,48118,48118) |
| 16383 | **(35748,35856,47567)** | (48118,48118,48118) |
| 16384 | (41157,41157,41157) | (48118,48118,48118) |

All samples are above the clipping threshold. A one-code step introduces
OKLab chroma 0.0675 and the next step removes it. White balance gives
the tied block (1,1,2). In `highlights.wgsl::lch_recovered_rgb`, the
test `r != g_max && g_max != b` skips chroma reduction when red equals
green. The squared chroma denominator is **4**, well above the existing
1e−12 guard. All three limited channels are equal so the numerator is
zero. The intended result is their original mean lightness in all three
channels.

Swap the test to AsShotNeutral (½,1,1) and vary blue instead. The
green/blue tie gave **(45340,35850,35943)**, chroma 0.0450, with the
same neutral neighbours as above. The function also serves binned
inputs. Use the actual norm to guard division. Check partial clips and
both sides of a blown contour. This changes existing LCh edits.

### 22. Color Mixer Hue loses range in 1.6.0 (fixed)

[GitHub #235](https://github.com/Duecki1/CalibRaw/issues/235) reports
that yellow and green no longer reach red and blue on new edits. In
`view_transform.wgsl`, v1.5.1 requested 1.8 times the adjacent hue gap
at ±200 before band weighting. The v1.6.0 ordered curve allows only
0.45 times that gap. This is separate from Saturation in 2 and output
gamut compression in 4.

New photo and mask adjustments request 1.8 gaps again. Older active edits
keep their original response. This also explains why the same slider can
behave differently on different files. The report provides screenshots.
The following measurements use a synthetic chart, without the reporter’s RAW.

**Range.** Export a 1440 × 288 sRGB PNG at 16 bits per channel through
`calibraw-develop-export` with neutral edits and one Hue slider moved.
Top 96 rows have OKLab L = 0.68, C = 0.075 and hue x/4 degrees. Decode
the exported sRGB to OKLab at y = 48. The yellow sample at x = 439
starts at 109.805° and the green at x = 570 at 142.464°. All three
columns use the same current exporter with different sidecar responses.

| Slider | Original (schema 5) | Limited (schema 6) | Wide (schema 8) |
| --- | ---: | ---: | ---: |
| Green +200 | 225.88° | 165.99° | 236.55° |
| Green −200 | 90.24° | 127.74° | 83.56° |
| Yellow +200 | 164.33° | 124.53° | 168.71° |
| Yellow −200 | 14.86° | 84.16° | 7.22° |

**Order and trade-off.** In `gpu/mixer_hue.rs` each offset bounds every
other by ±0.9 times the shortest circular distance. Taking minima, maxima
and the final average of the bounding functions preserves this slope
bound. An interval of width w therefore maps to between 0.1w and 1.9w.
Moving green past aqua must carry aqua along. Opposing sliders can limit
one another. The old weighted bands could cross.

As a numerical cross-check, enumerate all 3⁸ combinations of −200, 0
and +200 using the Rust anchor values and a float32 transcription of the
two passes. Across all 52,488 adjacent gaps, including the wrap, the
minimum and maximum width ratios were 0.09999907 and 1.9000009.
No gap closed.

In `view_transform.wgsl` compressed intervals retain the monotone rational
quadratic. For expansion the offset slope ramps up and down over the
outer tenths, so its peak is at most 0.9w/(0.9w) = 1. The hue slope stays
between 1 and 2 there. Both meet at slope 1 at each anchor. This argument
applies at fixed lightness and chroma before gamut mapping.

On row 48, count circular differences including last to first. Original
Green +200 reversed 111 steps, worst −0.845°. Wide reversed two, both
under 0.001°. Across the four single sliders above, alternating ±200
and Red +200 with Magenta −200, the largest backwards step for Wide
was 0.0028°, also seen with Limited on the alternating case.

**Noise.** In rows 96–191 put twelve 120 px patches at 53, 85, 110, 120,
130, 142.5, 160, 180, 210, 266, 300 and 340 degrees. Add independent
hue jitter with NumPy `default_rng(42).normal(0, 2, (96, 1440))`.
Measure the central 100 × 88 pixels of each patch. For Green +200 the
142.5° patch has standard deviation 2.84° / 2.07° / 2.11° in column order
above. The 130° transition has 4.10° / 4.11° / 3.99°. Some colours still
show more noise than in 1.6. With Yellow −200 the 142.5° patch reaches
2.80° versus 2.19°. In the bottom sweep at C = 0.004, rows 200–287
match neutral edits exactly across these settings.

**Compatibility checks.** Compare all 151 previous RGB16 render references
pixel by pixel with the rerender on the same Vulkan GPU. All matched.
The new `scene/mixer-wide-hue` and `scene/mask-mixer-wide-hue` cases
cover the global and radial-mask paths. On the final workspace run all
153 renders matched their local PNGs exactly. The `mixer-hue-v1.6` sidecar
fixture checks that both active edits keep the limited response on save.

[Item 24](#24-color-mixer-hue-drags-neighbouring-colours-along-fixed) replaces
this response for new edits.

### 23. Camera Match consistency and colour loss

The original fit started from the as-shot reference, matched median
luminance with exposure, then fitted a shared tone curve, a linear RGB
matrix and optionally a 9³ residual table. Selection uses the baked 33³
tables in `pipeline/camera_look/fit.rs`.

**Exploratory trial.** Run `calibraw-camera-match` on Demo1, Demo2,
Demo2.5 and Demo3.5. All 78 files fitted, including duplicate photos.
Use the same alignment, exposure and sample positions for both runs.
At the fitted exposure, render two probes through the editor’s real
white-balance conversion, +10 mired offset and +10 displayed tint.
Estimate the change in Lab a* and b* from each. On training pixels only,
solve for the two offsets by weighted least squares against the preview.
For rendered chroma C and distance d in a*, b*, use
1/(1 + (C/20)² + (d/10)²). Limit the result to ±30 mired and ±20 tint.
Render once more with both offsets before fitting the curve and matrix.
The experimental code was removed.

| Measure across 78 files | Current | Temperature and Tint trial |
| --- | ---: | ---: |
| Mean CIEDE2000 before curve and matrix | 2.128 | 1.965 |
| Mean after selection | 0.986 | 0.996 |
| Mean of per-file 90th percentiles after selection | 1.824 | 1.847 |
| Files using the residual table | 9 | 12 |
| Files with no accepted look | 5 | 5 |

The first three rows average per-file CLI scores rounded to hundredths.
Selection uses the accepted table or the reference on rejection. Scores
use the held-out 16 px blocks, which also drive model selection. The
white-balance trial improved the starting mean on 59 files. After selection
23 improved, 34 worsened and 21 tied at printed precision. This measures
preview agreement, without measuring full-resolution detail or clipping.

**Implemented after rank 15.** Compare two complete fits per photo.
[RawTherapee's colour temperature code](https://github.com/RawTherapee/RawTherapee/blob/dev/rtengine/colortemp.cc)
converts between temperature, green and multipliers.
[darktable's colour calibration](https://docs.darktable.org/usermanual/5.6/en/module-reference/processing-modules/color-calibration/)
separates sensor white balance from later colour correction. CalibRaw
estimates relative camera gains directly from the embedded preview. This
works without a reliable Kelvin value. Temperature and Tint remain the
user's controls. The gains apply after sensor reconstruction and before
the camera-to-working transform. They scale in stops with Camera Match
amount. Only a look with nonzero gains needs sidecar schema 13.

Reuse the best exposure render. Probe red and blue separately at +⅛ EV
relative to green through the same renderer. Use the trial's least squares
weights with preview chroma, clamp each correction to ±1 EV and skip the
second fit if both are below 0.02 EV. Monochrome renders skip the probes.
Use the same alignment, exposure and sample positions for both fits,
including pixels the correction clips. Keep the correction only when
mean error falls, p90 does not rise and the mean falls by at least 0.05
or p90 by at least 0.10. These are selection margins for near ties.
The CLI now reports and dumps the selected render, including the canonical
render on rejection. Two probes and a possible extra fit increase load time.

**Measurements against `bc79ab43`.** Deduplicate the TestFiles RAWs by
content. Of 76, 37 lacked a usable preview and one failed alignment
(correlation 0.941). The 38 remaining photos include the requested Canon
example and ten evaluation photos from taking every fourth sorted path.
Seven selected the correction. The other 31 selected PNGs and all 38
canonical PNGs matched the old renders byte for byte. Another run on
Demo1, Demo2, Demo2.5 and Demo3.5 gave 59 more distinct RAWs after
excluding duplicates within Demo and across both sets. Neither metric
increased for any of the 97 photos at printed precision. The held-out
blocks drive selection, so these numbers measure preview agreement.

| Set | Photos | Old mean / p90 | New mean / p90 | Improved |
| --- | ---: | ---: | ---: | ---: |
| TestFiles | 38 | 1.130 / 2.151 | 1.087 / 2.062 | 7 |
| TestFiles evaluation subset | 10 | 1.182 / 2.003 | 1.174 / 1.983 | 1 |
| Additional Demo photos | 59 | 1.026 / 1.901 | 1.016 / 1.886 | 6 |
| All distinct fitted photos | 97 | 1.067 / 1.999 | 1.044 / 1.955 | 13 |

Each number averages per-file CIEDE2000 scores printed to hundredths.
Keep the residual acceptance threshold. On `069A9253.CR3` the corrected
residual would reduce p90 from 6.68 to 6.12 but mean error by only 0.18
(6.5%). A single example gives limited evidence for relaxing the guard.

**Full exports.** On `069A9162.CR3`, LibRaw's derived D65 multipliers
match the loader's starting ratios. The selected correction is −0.274 EV
red and +0.261 EV blue. Mean / p90 fell from 2.18 / 4.43 to 1.73 / 3.12.
In the 6022×4024 export, a forehead patch (46–51% across, 24.5–29% down)
moved from 64.1° to 53.9° in Lab hue, against 54.1° in the JPEG.
The shadow patch's median absolute luma Laplacian stayed at 0.00354.
The shirt's p95 horizontal luma difference rose from 0.0437 to 0.0488.
These are local proxies for noise and detail in encoded sRGB. No channel
reached the 16-bit ceiling on this photo, `069A9253.CR3` or the neon DNG
`20261009_231516.dng` in either export. On the saturated `IMG_5660.CR2`,
five pixels reached the ceiling before and zero after. Its p95 Lab chroma
changed from 119.95 to 119.71.

Reloading the Canon fit, half amount gave 56.7° on the same patch.
Zero amount matched the disabled export byte for byte. Custom temperature
and tint still changed the export. Reset with Camera Match enabled restored
the same fit at full amount. Reset with it disabled removed the fit.
Remove and add Camera Match to refit a photo with a saved look.

**Skin spoiled by a dominant colour (fixed 2026-12).** On `IMG_9525.CR2`, a
flash portrait in front of a blue curtain, Camera Match turned skin
yellow-green. Skin was about 1.5% of the compared pixels, the curtain 71%. The
least squares matrix suited the curtain and shirt and kept 0.69 of red, and
the guard accepted it because the held-out mean fell from 3.00 to 0.84.
Flash is not the cause: `DSC01719.ARW` and `DSC01814.ARW`, without flash,
failed the same way, and other flash photos did not.

The guard now also compares eight hue sectors and the neutrals with the
canonical render, on all compared pixels. It refuses a look that raises a
group's median hue error by more than 5° and 2.5 ΔH*ab, or its mean CIEDE2000
by more than 1, for groups of at least 0.5% of the pixels. The angle alone
refused good looks over pale greens. The hue limit does not apply to a group
whose CIEDE2000 at least halves: on a DNG rendered 1 EV darker than its
preview, 1% of orange leaves otherwise cost the sky its colour. After a refusal the fit weights colours
by the square root of their area, then tries the tone curve alone.
A stronger pull of the matrix towards the identity did not help.

Compared with the previous build on Demo and TestFiles, 284 of 296 selected
renders stayed identical and 12 changed. The mean selected CIEDE2000 went from
1.069 to 1.067 over 282 file names and the mean p90 from 2.027 to 2.018. On
`IMG_9525.CR2`, three skin patches were 7 to 13° off the preview in Lab hue
and are now within 4°. Colours under 0.5% of the pixels are not protected.

**Red and orange patches on skin (fixed 2027-01).** On `uwu_999_51.CR3`, a
portrait taken with an RF 50mm F1.8, Camera Match broke skin into red and
orange patches. The camera brightens the corners of its JPEG by about 1.2 EV
to undo the lens's vignetting; the RAW render does not. Skin at the centre and
the shirt at the edge then needed different corrections, and the matrix
separated them by their small difference in chroma (its green row was −0.53,
1.18, 0.37). The mean and every group's median hue still improved, so the
guard accepted it.

The fit now finds the corner exposure first. The correlation of the luminance
ranks that align the two images peaks at the strength that also gives the
lowest error: on four photos with that lens, rendered at 0 to 2 EV, both agreed
to within a step of 0.25 EV. Applying the full Lensfun profile instead
overcorrects, as the camera corrects only part of the vignetting.

The guard also compares how much a*, b* vary around their local mean (σ of 3
of the fit's 256 pixels) in each group, and refuses more than 1.4 times the
larger of the preview's and the canonical render's. Without the corner
exposure, `uwu_999_51.CR3` reached 2.56, two photos with visible orange
fringes 1.53 and 1.62 (`IMG_8970.CR3`, `k you ve.CR3`), and every other photo
at most 1.28.

On 100 distinct RAWs of Demo and TestFiles, of which 95 have a fitted preview,
the search found brighter corners in 13. In 8 they removed 60 to 95% of the
brightness disagreement (one minus the correlation), in 5 only 18 to 33%, and
two of those 5 fit no better with them: `IMG_9525.CR2` and a DNG with extreme
settings, whose p90 rose from 5.99 to 6.70. Below half, the photo is therefore
fitted both ways, and the corners stay only for a clearly better look. That
leaves 11 photos with corners of 0.33 to 1.19 EV. Mean and p90 fell on all of
them, `uwu_999_51.CR3` from 1.93 / 3.69 to 0.58 / 0.94. The two photos with
orange fringes now use the tone curve alone, without the fringes, and score
0.78 / 1.41 to 0.93 / 2.10 and 0.82 / 1.36 to 1.25 / 2.35. The selected renders
of the other 82 are byte for byte the same. The mean over all went from
0.981 / 1.782 to 0.911 / 1.668. Every fit makes one more render than before,
and up to 8 more where the search finds corners.

With the Lensfun vignetting correction on, measured with a temporary build as
`calibraw-camera-match` applies no lens correction, the four photos of that
lens score 0.59 to 0.80. This leaves out how far the profile brightens the
corners beyond the camera, 1.0 to 1.3 EV here, which the look does not undo.
One of them was refused before.

### 24. Color Mixer Hue drags neighbouring colours along (fixed)

[GitHub #247](https://github.com/Duecki1/CalibRaw/issues/247) reports that
Yellow below −100 turns skin magenta, and that Orange to the right moves
foliage. Both come from item 22. A band may move 1.8 gaps, so it passes the
next anchor, and the response kept all hues in order, so it pushed that anchor
ahead of it. Full travel, untouched neighbours and a fixed order cannot all
hold. Item 22 gave up the neighbours. This gives up the order.

**Response.** `Spacing::Trailing` in `gpu/mixer_hue.rs` limits only the
stretch between two anchors, to 3 times. Stretching spreads hue noise. A band
passing the colours ahead leaves their anchors where they are, and the hues
between run backwards with a slope of −1 at most. Behind the band, the next
anchor follows as far as the limit requires. 3 is the smallest whole stretch
at which a single slider never moves the second one. The worst case, Blue
−200, needs 2.94. In the shader all intervals use the eased interpolation,
whose slope peaks at 1 + 2/0.9 = 3.2.

A float64 transcription of the packing and the shader gives these anchor
offsets in degrees. The slope range covers all 3⁸ combinations of −200, 0 and
+200.

| Slider | Wide (schema 8) | Current (schema 14) |
| --- | --- | --- |
| Yellow −200 | red −30, orange −51, yellow −103, green −73, aqua −26 | yellow −103, green −37 |
| Orange +200 | magenta 27, red 81, orange 103, yellow 51, green 22 | red 56, orange 103 |

The hue slope stays between −3.0 and 3.2. For single sliders at ±200, v1.5.1
reached −5.4 and 6.8 and the wide response 0.02 and 2.0, so new edits carry
more hue noise than in 1.6.1 and less than in 1.5.1.

**On the reporter's RAW.** Export it with neutral edits except Hue. Medians of
the OKLab hue change from the neutral export, at 600 px width:

| Edit | Area | v1.5.1 | Wide | Current |
| --- | --- | ---: | ---: | ---: |
| Yellow −150, Green −200 | face | 0° | −16° | 0° |
| Yellow −200, Green −200 | face | 0° | −40° | 0° |
| Yellow −200, Green −200 | foliage | −78° | −84° | −77° |
| Orange +200 | foliage | 0° | 39° | 0° |

**Limits.** Red and Orange are only 23.5° apart, so the colour behind the move
still follows at the ends of the range: Orange +200 turns lips orange, and Red
−200 moves the orange anchor by 62° (32° in v1.5.1, 88° with Wide). Removing the carry
altogether left blotches in the skin at Orange +200.

**Compatibility checks.** All 191 previous render cases, including both wide
ones, match the renders of `cad6eb6b` on the same GPU pixel by pixel. The
reporter's RAW with a schema 8 edit does too. `mixer-hue-past-orange`,
`mixer-hue-past-yellow`, `mixer-hue-opposed` and `mask-mixer-hue` cover the
current response. The `mixer-hue-v8` fixture checks that a wide edit stays in
schema 8, and `mixer-hue-mixed` a wide photo beside a mask with the current
response.

## Pipeline evidence

### What the regression run establishes

At `9644bcbf` all 79 application WGSL files under
`crates/calibraw-gpu/src/shaders/` are accounted for below, grouped by
the property checked. Names omit `.wgsl`. The checks use the assembled
programs, including generated declarations. Vendor examples and compiler
polyfills are outside this inventory.

- `CALIBRAW_SPIRV_VAL=/usr/bin/spirv-val cargo test --locked -p calibraw-gpu`
  passed all 27 library checks and render parity. This includes Preview
  and High shader validation, Vulkan SPIR-V validation, effect dispatch,
  GPU draws or dispatches across sensor layouts, Rust/WGSL layouts,
  bindings and selected halo bounds. These catch implementation errors.
  A valid program can still produce the wrong photograph.
- Independently decode each pair of 16-bit PNGs from
  `data/render-parity/GROUP/CASE.png` and
  `target/tmp/render-parity/GROUP-CASE.png`. **151 of 151 matched in
  every RGB channel of every pixel** on this GPU, stronger than the test's
  tolerance on block means. Of 97 same-size sRGB scene outputs, all 96
  alternatives differed from default. Two cases matched their own
  group's default exactly, `bayer/hot-pixels` on a clean input and
  `bayer-binned/capture-sharpening`. Matching stored output proves
  repeatability here. It also preserves existing errors such as the
  schema 6 reversals.
- **Binned capture sharpening.** Repeated with explicit schema 7
  deconvolution on the 144 × 96 binned Bayer input. Compare against
  default. Turning Amount off changed 4,210 pixels by up to 25 codes.
  At Amount 150, Radius Auto, 0.4, 0.5, 0.6, 0.8, 1 and 2 gave maximum
  absolute differences of 0, 24, 0, 256, 3286, 10314 and 32725 codes.
  The identical pair therefore does not imply a disabled pass. Auto
  uses the synthetic source's 0.5 px fallback, giving σ = 0.25 after
  binning. The nearest axial Gaussian weight relative to the centre is
  exp(−8) ≈ 0.000335. Use a larger explicit radius to exercise a change
  in iteration count, keeping the auto case as a separate control.

### Sensor to display

| WGSL files | Evidence and limits |
| --- | --- |
| `common`, `raw_sampling`, `highlights`, `cfa_linear`, `raster_finish` | With calibrated black B below white W, (sample − B)/(W − B) maps B to 0 and W to 1. The [−1,4] clamp retains some below-black values and headroom. Clipping is tested in sensor coordinates before lens shading. Mono replicates a single value across RGB. Items 1, 10 and 17 test what reaches this stage. In the guided two-known estimate, equal positive inputs v and zero chroma give (∛v)³ = v above the numerical floor. See 21 for the separate LCh failure. |
| `pass1`, `pass2`, `pass3`, `pass4` | The two uniform Bayer fields remained uniform through the four-pass RCD pipeline including the borders. The edge and noise measurements above bound the combined default result. Separating demosaic, capture sharpening and the tone curve requires intermediate camera RGB. |
| `xtrans/markesteijn`, `xtrans_demosaic`, `xtrans_finish` | The GPU check `xtrans_demosaic_matches_darktable_markesteijn` passed on a shifted 64² X-Trans pattern. Twelve selected interior points, two per class, agree within 0.00001 in camera RGB with the double-precision transcription of darktable 5.6.1, three passes and one smoothing pass. Ties, edges, false colour on fabrics and the AI path in 16 remain separate questions. |
| `dual_demosaic`, `dual_demosaic_detail` | Replay the 19 `dual_order` comparisons from `dual_median9` on all 512 binary inputs. Output index 4 agreed with “at least five ones” in every case. Thresholding commutes with min and max, so this proves the median for finite inputs. It says nothing about the choice of blend threshold. |
| `noise`, `color_denoise`, `noise_ca_finish`, `chromatic_aberration` | For s = (r+2g+b)/4, u = (r−b)/2 and v = (r−2g+b)/4, substitution recovers (s+v+u, s−v, s+v−u) = (r,g,b). Squared coefficients propagate independent variances. See the measured noise and edge tradeoff above. CA holds green fixed and its reach passes the tile contract. The fit to a particular lens remains unverified. |
| `capture_deconvolution`, `detail_capture`, `detail_scale_space`, `detail_utils` | Zero detail gives zero signed threshold response. The support contract, edge measurements, uniform sharpen case and repeated tiles below cover different failure modes. The observed undershoot warrants checking high-contrast contours. |
| `scene_source`, `profile` | Film density is zero at the film base and a transmittance floor of 1/16384 caps the log range at 14 stops. Profile lookup wraps hue, bounds the other axes and restores the headroom scale. The shoulder 1 − r exp(−(x−start)/r) joins at start = 1−r with slope 1. Colour accuracy still depends on the profile. |
| `color`, `basic_adjustments`, `scene_adjustments`, `view_transform`, `tonemap`, `tone_common`, `tone_analysis`, `haze`, `haze_analysis` | A 256-bin histogram spanning −16 to +12 EV has midpoint error at most 0.0546875 EV **inside** that range. Exposure factor 2^(EV × weight) gives unity at zero weight and the specified gain at one. See 2–9, 11, 14 and 15 for tests of the composed transforms. A wide ordered ramp missed both narrow-range and spatial failures. |
| `look_lut`, `remove_composite` | For ordered cell fractions 1 ≥ a ≥ b ≥ c ≥ 0, tetrahedral weights (1−a, a−b, b−c, c) sum to one and reconstruct the fractions along the selected axes. This preserves affine LUTs in the interpolation domain. Base + α(patch − base) gives the two endpoints at α = 0 and 1. Real LUT domains and inpainting boundaries need separate comparisons. |
| `geometry_resample`, `output_finish` | The homography guards the vanishing line. Dividing the Mitchell sum by the nonzero sum of weights preserves constants. CPU Lanczos3 resize also normalises truncated support. See the output ramp below for quantisation. Constant preservation alone cannot exclude aliasing or ringing. |
| `preview_histogram`, `preview_clipping` | Each accepted sample increments one bin in each of four disjoint 256-bin ranges. Luminance uses linear sRGB weights and returns to the display axis. The shadow predicate needs all channels ≤ 0 and the highlight predicate any channel ≥ 1. Pure red therefore triggers highlights alone. This is developed display clipping, separate from sensor clipping. |

### Effects and scene depth

| WGSL files under `mask_effects/` unless stated | Evidence and limits |
| --- | --- |
| Root `creative_effects`, `effect_api` | Blending by coverage gives the incoming value at zero and the effect at one for ordinary interpolation. The dispatch and slot checks cover IDs and settings. `submask-opacity`, `mask-shaping` and `masks` differ from default. This leaves real brush feathering and segmentation boundaries to inspect. |
| `blur`, `motion_blur`, `radial_blur`, `tilt_shift`, `defocus`, `pixelate`, `edge_glow`, `color_fringe`, `film_finish` | See the uniform input and seam measurements below. Uniformity tests normalisation and border handling. It cannot establish the shape of the blur disc or quality at depth discontinuities. |
| `glow`, `styled_glow`, `neon`, `scene_emission`, `scene_environment`, `scene_lights` | Disabling scene light gates the emitter contribution to zero. The radial term 1/(1+d²/reach²) halves at one reach. `glow-split`, `glow-star`, `glow-scene-light` and `neon-scene-light` reproduced their references. No absolute radiometry is implied. |
| `fog`, `smoke`, `medium` | The derivative of the onset integral is 3u²−2u³ over the rise, joining the zero and constant-density segments with slopes 0 and 1. Zero optical thickness gives unit transmission. `fog-silhouette-sky` and `smoke` check repeatability at boundaries. |
| `light_shafts`, `light_shafts_flat`, `relight` | The flat path bounds integration to 32…192 taps. Relight aggregates lights at instance zero. `light-shafts-2d-rotation` and `relight-eight-lights-shadows` reproduce the stored rotations and multiple-light result. Convergence against a denser integral remains unmeasured. |
| `legacy/halation`, `legacy/highlight_glow`, `legacy/lens_blur`, `legacy/light_rays` | Highlight glow sums 80 opposite pairs divided by 160, preserving a constant emitter. See `halation`, `lens-blur` and `light-rays-sources` for current parity. This run did not compare every legacy effect to an original release binary. |

| WGSL files under `scene/` | Evidence and limits |
| --- | --- |
| `camera` | For Q away from 1, log(1+(Q−1)t)/log Q inverts t = (Q^c−1)/(Q−1). Both use the identity in the near-one branch. This checks control coordinates. |
| `bake_common`, `bake_accumulate`, `bake_depth`, `bake_mips` | Core-only sums and counts exclude halo duplicates. Separable extrema give rectangular extrema. Including the odd last child preserves constants at odd extents. Successive means over unequal groups need not be area averages. |
| `bake_focus` | For an ideal Gaussian-blurred step the peak gradient scales as inverse width. Reblur at σ = 1 and 3 gives σ² = (9−R²)/(R²−1) for gradient ratio R. The 1.005 guard avoids the singularity at one. Texture and depth errors violate the step assumption. |
| `bake_coverage`, `bake_layers`, `geometry` | Adding the same residual to near and far changes their composite by α residual + (1−α) residual, exactly the residual. This checks recomposition before nonlinear clipping. `relight-silhouette-sky` and `lens-blur-depth` cover specific boundaries. |
| `shadow_raster`, `visibility`, `lights_common`, `air_light` | Reverse depth near/z inverts to z at positive depth. Normalised visibility weights return 1 for an unblocked footprint. Sky rejection and occlusion have regression examples in `relight-sky` and `relight-cast-shadow`. Light leaks and thin occluders still need ground truth. |

### Additional export measurements

- **Hot pixels.** Compare each hot-input output with the clean default
  for that sensor at the same binning. Count pixels with ΔE_OK > 0.02
  before and after enabling correction. Bayer went from 41 to 4, X-Trans
  51 to 5, mono 41 to 12 and binned Bayer 32 to 3. Enabling correction
  on clean Bayer gave exactly its default. This is improvement with
  residual differences, including the challenge of pairs and borders.
  `sensor_defects.rs` estimates from sound neighbours of the same colour.
  A normalised weighted mean preserves a constant among those neighbours.
- **Ramps.** In the 73 scratch cases above, the 20 individual extremes
  (±100 each of Blacks, Clarity, Contrast, Dehaze, Highlights, Saturation,
  Shadows, Texture, Vibrance and Whites) all preserved nondecreasing
  luminance on row 24. Clipping can hide a reversal, hence the −3 EV
  check for 7. A neutral ramp tests no chromatic discrimination.
- **Flat fields.** Use a 291 × 193 sRGB PNG, RGB16 (30000,35000,25000),
  with neutral schema 7 edits and the named global effect settings from
  `data/render-parity/scene/`. Every pixel matched input at default and
  for `blur`, `motion-blur`, `radial-blur`, `tilt-shift`, `pixelate`,
  `color-fringe-lens`, `color-fringe-shift`, `sharpen` and `edge-glow`.
  `lens-blur-even` drifted by at most 22 codes, maximum ΔE_OK 0.000175
  rounded up. With `grain` the mean differences were (−3.48,−2.80,−1.23)
  codes. One field cannot establish unbiased noise across seeds.
- **Tile boundaries.** In a 2112 × 96 RGB16 PNG repeat the same row
  R = 30000 + 11000 sin(2πx/64) + 3000 cos(2πx/8),
  G = 35000 + 0.2(R−30000), B = 55000−R, rounded to integers. Compare
  the 32 columns centred at each core boundary (704 and 1408) with
  those 64 columns to the right, all rows. Default, Texture +80,
  Clarity +80 and both denoisers at 80 matched exactly. Motion blur
  (amount 100, angle 20°) matched **within one 16-bit code** across
  runs. Two local reruns matched exactly in both windows. The independent
  check reported a one-code difference in each. Local reruns also found
  one-code differences in 13 of 1,600 columns at x = 256…1855, outside
  both windows. This is consistent with rounding. There is no evidence
  of a motion-blur seam in this comparison.

  Dehaze +80 differed by up to 1151 codes. Its 160-cell
  analysis grid has 13.2 px per cell here, so one period shifts the
  sampling phase. At width 2560, 16 px per cell, the same comparison
  at 856 and 1712 gave maxima of 1 and 0 codes. The first difference
  warrants checking grid sensitivity. It does not isolate a tile seam.
- **Output colour and codecs.** A tagged 1024 × 96 sRGB PNG with
  neutral code 64x, x = 0…1023, gave ordered PNG ramps in all five
  output spaces. sRGB and Display P3 matched input exactly. Adobe RGB,
  ProPhoto RGB and Rec.2020 were within one code of
  `round(65535 × linear^(256/g))`, using g = 563, 461 and 614 from
  `output_color.rs`. Maximum channel spread was one code. This checks
  agreement with the declared tone curves. It cannot validate primaries.
  Independent imagecodecs decoding of default sRGB TIFF and JPEG XL
  recovered the original RGB16. JPEG stayed neutral within 1.24 levels
  of the fractional 8-bit input, with 20 downward steps on row 48.
  Lossy output is unsuitable as an oracle for small tone reversals.

### CPU processing and multiple images

Paths below refer to `crates/calibraw-core/src/pipeline/` unless stated.

| Area | Check and remaining risk |
| --- | --- |
| Sensor data, white balance and profiles | `raw_loader/white_balance.rs` returns the as-shot gains and transform directly at zero offsets. This preserves a measured white without a temperature round trip. Item 1 checks one such white. `raw_loader/raster_clipping.rs` excludes float rasters with a maximum above 1 plus tolerance from its pile-up heuristic, protecting HDR values like those below. A lone outlier could also suppress genuine clipping detection. Items 10, 17 and 20 limit confidence in DNG input. No camera-by-camera equivalence of LibRaw and rawler is claimed. |
| Calibration | In `calibration.rs` both adjusted A and original W map (1,1,1) to the same white, so W⁻¹A preserves the neutral axis. Compute each primary's angle about white with atan2, take the positive cyclic gaps R→G, G→B and B→R, then add the allowed openings of 36°, 36° and 27°. The maximum gaps are approximately 148.3045°, 166.3403° and 144.3552°. Each remains below 180° and every radial multiplier is at least 0.5. Thus white stays strictly inside the triangle even with opposed sliders. This rules out a singular primary triangle in exact arithmetic. |
| Tone curves and colour selection | In `sigmoid.rs` the scalar response for valid coefficients composes a positive power, x/(1+x) for nonnegative x, another positive power and positive scale. Each is nondecreasing. In `camera_look/mod.rs` consecutive knot maxima make each linear segment nondecreasing. A following matrix or residual can still move a colour. `point_color.rs` and `view_transform.wgsl` give unit weight inside the selected interval. For nonzero tapers at least 1e−5 wide, both use the same smoothstep. Narrower GPU spans have a floor, so equality at hard edges is unproved. |
| Manual lens correction | In `lens_correction.rs`, the derivative of r(1+kr²) is 1+3kr² ≥ 1−3 × 0.15 × 1.4² = 0.118 over the zoom search. Hence the radial model cannot fold. Vignetting adds zero stops at the centre and up to ±2 at a full-radius corner. This tests the continuous manual model before grid sampling. |
| Sampling, lens and proxies | `processing/tiles.rs` reflects mosaic samples with their CFA and black pattern and clamps raster borders. `processing/binning.rs` normalises triangle weights by colour, preserving a constant of each colour. For independent equal-variance sites the variance factor is Σw²/(Σw)² by linearity. See 17–19 for paths where input or weighting changes. The seam test leaves real lens distortion calibration and vignetting unmeasured. |
| Colour management | `color_profile/icc.rs` adapts white with Bradford and extends curves outside the unit interval. The identity curve preserves negative and HDR values. `rendered_loader.rs` warns and assumes sRGB for unsupported ICC profiles. LUT-based profiles therefore need dedicated colour references. In `display_raster.rs`, PQ divides absolute luminance by 203 and HLG divides by the inverse transfer at 0.75. Both reference whites map to 1 by construction. No physical HDR display or HEIF chart was measured. |
| Masks, remove and AI | Bilinear interpolation of bounded coverage stays bounded inside a cell because its coefficients are nonnegative and sum to one. The CPU AI run in 16 returned bit-identical reference outputs for sky, object and subject masks. Remove measured 117.60 dB PSNR against its reference, minimum 40 dB. These results test model reproducibility. They cannot establish accuracy against hand-labelled hair or subject edges. |
| `hdr.rs` | If every covered exposure-normalised value equals v, the primary sum is Wv and fallback mean v. The quotient (Wv+εv)/(W+ε) returns v even at W = 0 for positive ε and valid fallback. No moving-scene deghosting conclusion follows. |
| `focus_stack.rs` | For identical aligned, fully covered inputs every choice of detail gives the same residual I − expand(reduce I). The common base plus residuals reconstructs the signal in pyramid coordinates before final range handling, up to rounding. Focus breathing and moving edges require separate inputs. |

Two fresh cylindrical merges through `calibraw-panorama` (now
`calibraw-merge --kind panorama`) verified all
three pairs in each triplet. Both TIFFs had ICC profiles.

| Input under `TestFiles/panorama/` | Correspondences | Median alignment residual | TIFF |
| --- | ---: | ---: | --- |
| `realraw/UWU05129.ARW` through `UWU05131.ARW` | 460 | 5.47 px | 8127 × 3568 float32 |
| `20261121_000455.jpg`, `…458.jpg`, `…500.jpg` | 394 | 2.08 px | 5759 × 2288 uint16 |

Every float was finite, range −0.26175…10.64429, with 9,236,689 channel
values above one. The RAW stitch preserves headroom. The alignment
residuals justify checking fine seams, especially in the RAW set. They
are correspondence errors, not measurements of ghosting in the blend.

### Limits of the comparison

The strongest independent results here are the known-input calculations,
the DNG and TIFF controls and the matched darktable runs. To rank overall
quality, compare identical RAWs at matched white balance, tone, crop,
output size, gamut and sharpening. Include chart patches under known
illumination, fine detail at several orientations, clipped coloured
lights, skin, textured shadows and high ISO. Measure colour error,
aliasing, detail and noise together, then inspect full-resolution crops
blind. Lightroom, other GPU backends, mobile previews and the full
historical photo set remain unmeasured in this pass. No shader receives
a general exemption from future fixes on the basis of regression parity.

## Compatibility of the original fixes

Items 2, 3 and 7 changed how edits render. Each fix keeps the old
response for edits saved before it with a `legacy_*` flag per edit and
per mask, set by a migration in `crates/calibraw-core/src/migrations/` and
marked `migration: remove in v2.0.0`, as `mixer_and_shadows.rs` does for
Shadows and the mixer's Hue. Each fix adds a render-parity case and re-blesses
the goldens it is meant to change.

Items 2 and 3 introduced schema 7 for sidecars and presets: files of schema 6
and older get the flags, and an edit that uses a fixed control with its new
response is written as schema 7, which 1.6 reports as newer instead of
rendering it with the old response. An edit whose controls all keep their
old response renders the same in 1.6, so it is still written with the oldest
schema that holds it (`older_readers::schema_version`). On the GPU the flags
are bits of `legacy_luminance_tone` and of an adjustment slot's
`metadata[3]`, which made room for them by moving the effect ID up to bit 16
(`MASK_EFFECT_ID_SHIFT`). Item 7 also uses schema 7
(`LEGACY_DEHAZE`, bit 10). The follow-ups for items 5 and 6 use schemas 10 and 12 respectively.

Item 22 reserves schema 8 for active wide Hue edits, including masks.
The serialized `legacy_hsl_hue` field keeps its boolean type. True selects
the original response and false selects the limited one. For omitted flags
the migration restores active Hue edits through schema 5 as original and
schemas 6–7 as limited. In schema 8 omission selects wide. The GPU uses
bit 11 for the limited response.

Item 24 needs schema 14, which presets share, for active Hue edits with its
response. `legacy_hsl_hue` gains the name "wide" for item 22's response. Files
of schemas 8 to 13 leave it out as before, so 1.6.1 still opens wide edits that
are saved again. The GPU marks them with bits 7 and 11 together. A Color Mixer
group reset returns to the current response.

## Release notes

For 1.6.0:

- DNGs that give their white balance only as a white point (AsShotWhiteXY),
  such as those Lightroom makes from JPEGs, are balanced to that white point;
  1.5.1 rendered them too warm (item 1).
- Colours outside sRGB, such as stage lights, neon and LEDs, render with
  different hues than in 1.5.1 (item 4).

For the release with items 2 and 3:

- Color Mixer Saturation below 0 now also desaturates pale colours, so all
  bands at −100 give a grey image. Edits saved before keep their look.
- Color Grading Luminance preserves tonal order for the tested opposing
  wheels with Global at zero. The Global interaction in item 3 is open.
- Sidecars and presets that use either change are saved as schema 7, which
  1.6 cannot open.

For the release with item 4:

- Colours outside the output space keep their hue more closely: cyan, azure,
  green and yellow under strong Saturation or Vibrance no longer turn towards
  the nearest primary, and blue stage and LED light stays deep blue. Exports
  and thumbnails of existing edits change slightly, with no option to keep
  the 1.6 rendering.

For the release with item 7:

- Strong negative Dehaze no longer makes the brightest tones, such as a
  bright sky towards the horizon, darker than the tones just below them.
  Edits saved before keep their look.
- Sidecars and presets that add haze with the new response are saved as
  schema 7, which 1.6 cannot open.

For the release with item 22

- Color Mixer Hue can reach blue from green and red from yellow again.
  Large changes also move neighbouring colours. Existing active Hue edits
  keep their look. Reset the Color Mixer group to use the wider range.
  Sidecars and presets using the new range require a schema 8 reader.

For the release with item 24

- Color Mixer Hue no longer drags the colours ahead of a move along: Yellow
  can turn foliage red without turning skin magenta, and Orange leaves foliage
  alone. Existing Hue edits keep their look. Reset the Color Mixer group to use
  the new response.
- Sidecars and presets with new Hue edits are saved as schema 14, which 1.6.1
  cannot open.

## How it was measured

The numbers come from renders through `spawn_tiled_export`, the export path
`crates/calibraw-gpu/tests/render_parity.rs` uses, called from a scratch copy of
its `render()` outside the repository (AGENTS.md forbids adding harnesses).
Each case is a sidecar listing only its changes, merged into
`sidecar::default_edit_state()` as the parity test does. Outputs are 16-bit
sRGB PNGs, decoded to linear sRGB and converted to OKLab.

Scenes, all scene-linear Rec.2020 built with `LoadedRaw::from_scene_linear_rec2020`:

- **Parity scene**: `render_parity.rs`'s `scene()`. Its top band is an exposure
  ramp from −8 to +4 EV around middle grey.
- **Probe scene**, 512 × 240: a grey ramp from −10 to +6 EV relative to 0.1845,
  then OKLab chroma ramps from 0 to min(0.25, the Rec.2020 edge) at the eight
  mixer anchor hues (`MIXER_HUE_*`, view_transform.wgsl), at OKLab L 0.5
  and 0.7.
- **Hue/chroma chart**, 720 × 300: every OKLab hue across the width, chroma
  rising from 0 to min(0.30, the Rec.2020 edge) down each panel, at L 0.55
  and 0.75.
- **78 RAWs** from five camera makes (Sony, Fujifilm, Nikon, Olympus and DNGs),
  each reduced by `build_proxy` to a 1600-pixel edge after the source
  corrections, rendered with the default edit.

The synthetic scenes export without a tone curve (display equals scene up to
white), so display EV changes equal scene EV changes there. A camera profile's
tone curve will scale the display-side numbers on real photos.

Measures:

- **Tonal order**: the slope d log2(output luminance) / d input EV along a grey
  ramp, and the largest drop, in EV, of the output below an earlier (darker)
  input's output. A negative slope means darker input ends up brighter.
- **Colour difference**: ΔE_OK, the Euclidean OKLab distance. CSS Color 4 uses
  0.02 as its just-noticeable difference; 0.05 is clearly visible. Hue
  differences are counted only where OKLab chroma is at least 0.03.

The first measurement converted the scenes' Rec.2020 values to OKLab as if
they were linear sRGB, so every number that compares a render with the scene
was off: item 2's input chroma, item 4's closeness to the scene's hue and all
of item 9. Numbers that compare two renders were not affected.

## 1. One DNG changes colour overall between 1.5.1 and 1.6.0 (intended)

`Bright 4k.dng`, a third-party DNG (an underwater scene), renders with teal
water in 1.5.1 and blue water in 1.6.0 at the default edit: 90 % of pixels
differ by more than the JND, and the mean hue of its coloured pixels moves
from −166° to −137° (OKLab).

Cause: `8d51b5eb` (Fix pixel), which converts a DNG's AsShotWhiteXY to
multipliers as the DNG SDK does (`xy_white_balance`, through the colour
matrices at the white's temperature) instead of taking Rawler's conversion.
Bisected with `calibraw-develop-export`: its parent renders −166°, it renders
−141°, and `3b7b15cd` (item 4) moves the rest to −137°.

The file is a DNG Lightroom made from a JPEG (UniqueCameraModel `JPEG`): its
ColorMatrix1 is the D50-adapted XYZ to linear sRGB matrix, AsShotWhiteXY is
D50 and there is no AsShotNeutral. That white maps to camera RGB
(1.000, 1.000, 1.000), so the correct multipliers are 1, 1, 1, which 1.6.0
uses. 1.5.1 rendered its neutrals with red ×1.14 and blue ×0.82 against
1.6.0, a warm cast that turned the water teal. 1.6.0 is right. Lightroom's
embedded preview has a mean hue of −150°, close to the DNG's own data read
as linear sRGB (−148°); the remaining difference to 1.6.0 is the tone curve
and item 4.

Of the DNGs on the measuring machine only this one gives its white balance
as AsShotWhiteXY alone; the other kinds keep their 1.5.1 colours. Say it in
the release notes ([Release notes](#release-notes)).

## 2. Color Mixer Saturation −100 leaves pale colours tinted (fixed)

A band at Saturation −100 removed saturated colours completely but left pale
ones partly coloured, and setting all eight bands to −100, the usual
Lightroom way to grey, did not give a grey image.

Output OKLab chroma on the probe scene, input chroma measured correctly
(v1.5.1 and 1.6.0 render the same):

| Input chroma | Blue −100, L 0.5 | Blue −100, L 0.7 | All bands −100, L 0.5 / 0.7 | Default |
| --- | --- | --- | --- | --- |
| 0.020 | 0.015 | 0.018 | 0.015 / 0.018 | 0.020 |
| 0.036 | 0.007 | 0.016 | 0.007 / 0.016 | 0.036 |
| 0.050 | 0.000 | 0.004 | 0.000 / 0.004 | 0.050 |
| 0.080 | 0.001 | 0.001 | 0.000 / 0.000 | 0.080 |

With all bands at −100, 18 % of the colour patches' pixels kept a chroma
above 0.005, up to 0.0195. Global Saturation −100 gives 0 everywhere.

Cause: the band amount was multiplied by the sample's confidence
(`apply_color_mixer_values`, view_transform.wgsl), which includes
`chroma_confidence = smoothstep(0.10, 0.62, relative_chroma)` with relative
chroma `chroma / (0.028 + 0.095 L)` (`mixer_relative_chroma`), and a pale
colour below relative chroma 0.10 returned unchanged.

Fix: the confidence protects hue shifts and positive saturation from
noise-driven band selection near neutral. Lowering chroma cannot turn noise
into colour, so negative Saturation now applies in full, and a pixel without
chroma keeps its value. Hue and positive Saturation keep the confidence.
Edits and masks of schema 6 and older with a negative band keep the old
response (`legacy_hsl_saturation`, `migrations/mixer_saturation.rs`,
`LEGACY_MIXER_SATURATION`).

Result, against the done criteria:

- All bands at −100 leave no pixel above chroma 0.0001 on the probe scene;
  −50 halves every chroma.
- Blue −100 removes at least 99.3 % of the chroma of every blue from
  relative chroma 0.10 up, at L 0.5 and 0.7.
- On an ISO 25600 RAW (Sony A7C II), flat, dark, near-neutral areas at Blue
  −100 and Aqua −100 turn the noise of the selected hue grey and leave the
  noise of other hues as it was; the old response left a mottled partial
  desaturation. No new blotches.
- Grey stays bit-identical, and schema 6 edits render bit-identically to
  before.

Parity cases: `scene/mixer-desaturate` and `scene/mask-mixer-desaturate`.
The old response stays covered by `scene/color`, which decodes as schema 1.

## 3. Color Grading Luminance reverses tones (partly fixed)

Strong wheel Luminance made darker tones end up brighter than lighter ones.
Minimum slope and largest reversal on the parity scene's ramp (v1.5.1 and
1.6.0 render the same):

| Wheels, Luminance | Blending 0 | 25 | 50 (default) | 75 | 100 |
| --- | --- | --- | --- | --- | --- |
| Highlights −100, Midtones −100 | −2.62, 0.89 EV | −0.89, 0.47 EV | −0.28, 0.15 EV | +0.03 | +0.22 |
| Shadows +100, Midtones +100 | −1.99, 0.65 EV | −0.57, 0.26 EV | −0.06, 0.02 EV | +0.20 | +0.36 |
| Shadows +100 with Midtones −100 | −6.06, 2.07 EV | −2.75, 1.59 EV | −1.55, 1.15 EV | −0.93, 0.76 EV | −0.55, 0.43 EV |
| Midtones +100 with Highlights −100 | −6.06, 2.07 EV | −2.76, 1.59 EV | −1.55, 1.15 EV | −0.93, 0.76 EV | −0.55, 0.43 EV |

In isolation, Shadows −, Highlights + and Global did not reverse this
ramp. The first check had the worst pair the wrong way round. Midtones
+100 with Shadows −100 reverses no more than Midtones +100 alone,
because its gain rises with the input over the lower transition. Both
opposing pairs in the last two rows reversed at every Blending tested.

Cause: `color_grade_tonal_weights` fades each wheel over
`width = mix(0.60, 2.80, blending)` EV, a smoothstep whose steepest slope is
1.5 / width, and Luminance is applied as `exp2(mixer_luminance_ev(...))` with
up to 1.20 EV up or 1.45 EV down. The output reverses where the gain falls
by more than width / 1.5 EV across a transition. Masks use the same function
(`apply_local_color_grading`).

The original fix gave Luminance its own weights (`color_grade_luminance_width`).
It targets a maximum fall of 0.75 EV per EV (`COLOR_GRADE_LUMINANCE_MAX_FALL`)
and thus a minimum slope of 0.25 before rounding. Global can defeat this
bound as shown below. Rising transitions, sufficiently gentle falls and
the colour shift keep the Blending width. At Blending 50 with Global
neutral that covers Highlights or Midtones down to about −58 and Shadows
or Midtones up to about +71 against a neutral neighbour.
A strong fall reaches further. Highlights −100 at Blending 0 now fades in
over 2.9 EV instead of 0.6 EV. Edits and masks of schema 6 and older with any
wheel Luminance keep the old response (`ColorGrading::legacy_luminance`,
`migrations/grading_luminance.rs`, `LEGACY_GRADING_LUMINANCE`).

The original sweep reported a minimum slope of +0.246 across single
wheels, adjacent pairs and three-wheel peaks and valleys at ±100,
Blending 0, 25, 50, 75 and 100 and Balance −100, 0 and +100.
That report did not document the Global
combinations below. It also reported unchanged schema 6 renders.

Parity cases: `scene/grading-luminance`, `scene/grading-luminance-legacy`
(the same edit as schema 6, which keeps its reversal) and
`scene/mask-grading-luminance`.

### Reopened at `9644bcbf` with Global Luminance

The original pair with Global at zero is fixed. With Global active,
`color_grade_luminance_width` clamps each wheel plus Global **before**
calculating the transition width. `apply_color_grading_wheels` instead
blends the original wheels and adds Global **before the final clamp**
in `mixer_luminance_ev`. Clamping and interpolation do not commute.

Set Shadows +100, Midtones −100 and Global −100, Balance 0, all other
wheels and saturations zero, schema 7. The lower transition is sized for
0 → −1 (2.9 EV), but its actual unclamped amount runs 0 → −2. The
fall just before clipping can approach 1.45 × 2 × 1.5 / 2.9 = 1.5
EV per EV. On the parity ramp at y = 24, x = 142 and 162, output fell
from 13387 to 12105, **0.272 EV**, at both Blending 0 and 50. With
Global +100 the maximum drop was 0.218 EV.

Of 36 schema 7 combinations, **13 reversed**. Cross Global ±50, ±75 and
±100 with (Shadows, Midtones) = (+100,−100), (+100,0) and (0,−100)
at Blending 0 and 50. Even Global −50 and Midtones −100 alone at
Blending 50 reversed by 0.070 EV. Bound the derivative of the actual
weighted amount on its unclipped interval, including Global. Check the
shared masked path and preserve the original schema 6 behaviour.

## 4. sRGB output moves the hue of colours outside sRGB (fixed)

`3b7b15cd` (Fix wb and neon lights) replaced the sRGB output encoding's
constant-OKLab-hue chroma compression with an ACES-style compression of each
channel's distance from the neutral axis (`compress_display_distances_srgb`
in color.wgsl, used by `apply_output_encoding` in profile.wgsl; CPU mirror
`compress_gamut_distances` in color_profile.rs, which also serves the other
output spaces in output_color.rs). Its comment gives the reason: near sRGB
blue, a constant-hue map is ill-conditioned, and noise around a neon blue
flipped pixels between saturated blue and dull teal. The per-channel
compression does not hold hue: moving only the smallest channel changes its
ratio to the other two.

On synthetic scenes, same settings, the v1.5.1 build against the 1.6.0 build:

| Scene | Saturation | Largest hue change | Coloured pixels > 5° |
| --- | --- | --- | --- |
| Hue/chroma chart | 0 | 22.7° | 15 % |
| Hue/chroma chart | +100 | 22.9° | 24 % |
| Parity scene | 0 | 9.7° | 4 % |
| Parity scene | +100 | 20.4° | 20 % |

Saturation +100 against each version's own default render: v1.5.1 shifts hue
by at most 0.10°, 1.6.0 by up to 10.7°. Colours that stay inside sRGB change
by 0.00°. Cyan and azure change most, then yellow, orange and green; red,
magenta and purple hardly change.

On the 78 RAWs, with only the encoding swapped (1.6.0 against 1.6.0 with
1.5.1's encoding):

- Default edit: 72 photos change on fewer than 0.1 % of their pixels. Three
  change clearly (ΔE_OK > 0.05) on more than 1 % of the image.
- Saturation +50: 11 photos change by more than the JND on more than 1 % of
  the image.
- Two concert photos (5.4 % and 4.6 % of pixels clearly changed, hue up to
  22°): 1.5.1 rendered the blue stage-light beams cyan or teal, 1.6.0 renders
  them deep blue, which looks more like blue stage light.
- A blue LED fan ring changes the same way (1.3 %).
- A train's blue livery in daylight shifts by just above the JND (5.3 % of
  pixels above 0.02, none above 0.05).

Why 1.5.1 turned the beams teal: Rec.2020 blue has an OKLab hue of 245°,
20° towards cyan from sRGB blue's 264°, so holding OKLab hue and lightness
lands on a pale azure (chroma 0.07 to 0.13 instead of 0.2 to 0.3). And on
1.5.1's map, a change of input hue near sRGB blue moved the output up to
12.5 times as far as it moves a colour inside sRGB.

Fix: the distances keep ACES's curve, but every channel's distance is scaled
by the smallest ratio any channel's curve asks for, instead of each by its
own. The colour moves straight towards the grey of its largest channel, as
when white light is added, so it keeps its dominant wavelength. Lines to the
grey meet the cube's faces without corners, so the map stays well
conditioned, and Rec.2020 blue still lands on sRGB blue's hue. The largest
channel is kept, colours that fit with room to spare are unchanged, and the
map is still scale invariant. As planned, there is no per-edit flag: the
change reaches every export, and the release notes say so.

Result, measured on the encoding alone, applied offline to Rec.2020 exports
of the same renders (applied to 1.6.0's map, this reproduces the app's sRGB
export within ΔE_OK 0.0001 at the 99th percentile):

- Chart through the pipeline, coloured pixels more than 5° from 1.5.1's
  encoding: 9.9 % in 1.6.0, 2.3 % now at Saturation 0; 20.8 % and 4.3 % at
  +100. The largest change drops from 22.9° to 14.6°. These comparisons swap
  only the encoding, so they are below the table's, which compares whole
  builds.
- Saturation +100 against the same edit at 0 moves hue by at most 8.5°
  (1.6.0: 13.7°).
- Parity scene, out-of-sRGB pixels more than 5° from the scene's hue: 18.9 %
  in 1.6.0, 0.0 % now.
- Noise: the largest stretch of a small input change, against a colour inside
  sRGB, is 1.83 (1.6.0: 1.69, 1.5.1: 12.1), and 1.43 at blue (1.6.0: 1.18).
  Noisy neon blues come out with about the spread they go in with, and their
  chroma does not jump between saturated and dull as in 1.5.1.
- The two concert photos stay within ΔE_OK 0.05 of 1.6.0 on all but 0.01 %
  and 0.02 % of their pixels: the beams stay deep blue.
- On 23 photos from five makes at the default edit and Saturation +50, the
  share of out-of-sRGB pixels more than 5° from the scene's hue drops in
  every photo, for example from 26 % to 2 %, 28 % to 5 % and 14 % to 0.2 % at
  +50. Photos whose out-of-sRGB colours are blue light keep 1.6.0's shift, as
  intended.

Cost: a colour moved towards the grey of its largest channel gets lighter.
Rec.2020 blue at a third of white gains 2.2 times its luminance (1.6.0: 1.6
times), OKLab L 0.355 against 0.327. In the photos compared, out-of-sRGB
pixels are on average up to 0.011 lighter in OKLab L than in 1.6.0. Scaling the result
back to the input's luminance keeps the hue gain but renders the beams
visibly darker than 1.6.0, so it was not taken.

Re-blessed: 133 of the 148 parity goldens change, by at most ΔE_OK 0.081 and
beyond the JND on at most 4.2 % of a case's pixels, including the Adobe RGB,
Display P3 and ProPhoto cases, which encode on the CPU. Rec.2020 output and
most monochrome cases stay identical. The developed-thumbnail cache salt is
bumped, so cached grid thumbnails of edited photos render again.

## 5. Whites reaches the midtones (decision)

Whites +100 brightens middle grey by about 0.9 EV, as much as an Exposure
change, and reaches down to −4 EV.

Change in display luminance (EV), parity scene, 1.6.0 (v1.5.1 within 0.05 EV).
The probe scene gives other numbers, because the mask follows the scene's
percentiles:

| Scene EV | −6 | −4 | −2 | −1 | 0 | +1 | +2 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Whites +100 | +0.03 | +0.26 | +0.64 | +0.83 | +0.93 | +0.91 | +0.44 |
| Whites −100 | 0.00 | −0.08 | −0.20 | −0.26 | −0.29 | −0.30 | −0.30 |

Cause: positive Whites is a scene-linear gain of up to `whites × 0.95` EV
whose mask rises from the 5th percentile − 0.15 EV to the median + 0.55 EV
(`basic_positive_whites_offset_ev`, tonemap.wgsl:119-139). A pixel at the
scene median already gets about 95 % of it.

Adobe's [tone control procedure](https://helpx.adobe.com/lightroom-classic/desktop/help/tone-control-adjustment.html)
places Whites in the 90–100% histogram region and describes setting
the white clipping point. It gives no numerical EV response curve.

Decide what Whites should move. A retune needs a legacy flag for edits and
masks with non-zero Whites.

Recommendation (until decided otherwise): narrow Whites. As it is, +100 is a
second Exposure slider: the top end cannot be brightened without the whole
photo, and Whites and Highlights overlap almost completely. Target at +100:
middle grey moves by about 0.15 EV or less, and most of the effect lies in
the top two stops up to the scene's white. Keep the mask's adaptation to the
scene's percentiles. Narrow negative Whites (−0.29 EV at grey) the same way,
for symmetry. Edits and masks saved before keep their response through the
legacy flag. Compare matched Lightroom grey ramps at Whites ±100 across
several histograms before choosing a final target.

## 6. Highlights reaches the midtones (decision)

| Scene EV | 0 | +1 | +2 | +3 |
| --- | --- | --- | --- | --- |
| Highlights −100 | −0.13 | −0.80 | −1.33 | −0.84 |
| Highlights +100 | +0.10 | +0.59 | +0.49 | 0.00 |

On this ramp the shadows are untouched. The mask runs from the median
− 0.60 EV to the 95th percentile + 0.45 EV of the tone guide in
`tonemap.wgsl`. It reaches less far than Whites. The [rank 15 follow-up](#15-highlights-6) measures the reach after
narrowing Whites and records the schema 12 response. Item 14 covers
the separate ramp reversal.

## 7. Negative Dehaze reverses the brightest tones (fixed)

On the probe scene, with Exposure −3 so the bright end stays below white, the
largest reversal at the bright end of the ramp was:

| Dehaze | −50 | −60 | −70 | −85 | −100 |
| --- | --- | --- | --- | --- | --- |
| Reversal | none | 0.001 EV | 0.015 EV | 0.058 EV | 0.116 EV |

Measured again on a rebuilt probe scene; the first check had 0.013 EV at −70
and 0.119 EV at −100. The reversal sits near +5.5 EV input. On the parity
scene it is 0.005 EV at −100. Exposure does not change it: Dehaze reads the
profiled scene before Exposure, and the airlight and veil come from the
unexposed tone statistics. Renders at Exposure −2 and −3 with Dehaze −100
differ by 1.000 EV (median; 0.999 to 1.001 from the 1st to the 99th
percentile) on both scenes.

Cause: added haze maps a guide value g to v + (g − v) × c(g)^b, with
b = −amount after `perceptual_control`, v the added veil's guide value and
c = clamp(t, 0.33, 0.7). It rises with g while c + b (g − v) c′ ≥ 0; the
first check's condition left out b and holds only at −100. And c′ is mostly
not each cell's slope. On the probe ramp t ≈ 1 − 0.95 g, but each cell's
guided filter has a slope of only −0.43 to −0.59 near the reversal; the rest
of the fall comes from the offset changing from cell to cell. This is the
dark channel prior: a surface's dark channel scales with its brightness, so
its estimate t = 1 − ω dark / A lies on the line from (0, 1) through (g, t).
On the ramp (1 − t) / g measures 0.944, against ω = 0.95. So the first
suggested direction falls short: bounding each cell's slope only cuts the
reversal at −100 from 0.116 to 0.085 EV. Evaluating t at each cell's mean
guide was not tried. The map does not store that mean, and it would give
up the guided filter's per-pixel fit, which keeps an edge's sides apart,
for every negative amount (reasoning, not measured).

Fix: `haze_ordered_transmission` (haze.wgsl). Above the veil, c is raised
along the prior's line to the least function at or above it whose log-slope
against the distance from the veil, u = g − v, is at least −k, with
k = (1 − 0.25) / b. The distance from the veil then keeps a log-slope of at
least 1 − b k = 0.25 (`HAZE_ADDED_MIN_CONTRAST`, item 3's floor): at least a
quarter of the contrast a uniform veil leaves. The bound has a closed form,
is continuous in g and in the estimate, and leaves c unchanged below the veil
and wherever the bound already holds. The prior's line has the value
1 − (1 − t) v / g ≤ 1 at the veil, and the bound acts only where that
exceeds 0.33 (1 + k). Hence amounts down to about −42 (b = 0.369) render
bit-identically.

It leaves each cell's own guided-filter line alone. Bounding along that line
too kept every such line ordered: an offline emulation of the bound over
41,328 lines found no reversal, against 7,666 lines without it. But it
spread a soft bright halo around small objects in a bright sky, and on a dusk
photo the largest reversal grew from 0.080 to 0.127 EV. Neighbours across an
edge differ in their surroundings, not only in tone.

Edits and masks of schema 6 and older with negative Dehaze keep the old
response (`ExposureParams::legacy_dehaze`, `LocalAdjustments::legacy_dehaze`,
`migrations/negative_dehaze.rs`, `LEGACY_DEHAZE`, bit 10). Global and mask
amounts add up in one exponent, so `dehaze_amount_at` passes on the share of
the negative amounts that is legacy. A share of 1 renders exactly as before.
Between 0 and 1 the two transmissions are mixed, so a new mask's feather over
an old edit shows no seam. Edits whose negative amounts are all legacy are
still written as schema 6.

Result:

- The probe scene never reverses at −30, −50, −60, −70, −85 or −100. The
  smallest slope above +1 EV is +0.178, +0.174 and +0.171 at −70, −85 and
  −100 (before: −0.119, −0.381, −0.644). On the parity scene it is +0.234,
  +0.136 and +0.114 (before: +0.234, +0.099, −0.019), with no reversal.
- Changed pixels, against the share of the scene and the largest change:

  | Dehaze | −50 | −70 | −85 | −100 |
  | --- | --- | --- | --- | --- |
  | Probe scene | 0.05 %, 0.003 EV | 0.44 %, 0.056 EV | 0.75 %, 0.134 EV | 1.16 %, 0.233 EV |
  | Parity scene | none | 0.01 %, 0.001 EV | 0.26 %, 0.010 EV | 0.53 %, 0.028 EV |

- Bit-identical to before: schema 6 edits from −30 to −100 on both scenes;
  positive Dehaze at +50 and +100 on the probe scene, the parity scene and
  the chart; −100 at Exposure 0 on all three, where the affected tones lie
  above white; tile core edges of 64 and 200 against the default, on both
  scenes and one photo. Mask renders differ by 2/65535 between tile sizes,
  before the fix as after.
- Mixed edits: a global −50 saved as schema 6, with a new mask at −100 over
  the probe's bright end, reverses by 0.008 EV inside the mask, against
  0.116 EV with both legacy and none with both new. Across the feather it
  steps no further than either.
- 22 photos from five makes at a 1600-pixel edge, Dehaze −50 and −100. The
  measure: pairs of pixels 4 pixels apart, after a 5 × 5 box blur, whose input
  differs by more than 0.1 EV and whose output is reversed by more than
  0.01 EV. At −50 no photo changes. At −100 ten photos change by more than
  0.03 EV (the other 12 by at most 0.021 EV), by ΔE_OK 0.041 at most and
  beyond the JND on at most 4.3 % of the pixels. Reversed pairs per million
  in the photos that changed most, with the largest reversal:

  | Photo | Before | After | Largest change | Pixels changed > 0.01 EV |
  | --- | --- | --- | --- | --- |
  | Valley under bright cloud | 1264, 0.157 EV | 489, 0.096 EV | 0.150 EV | 4.6 % |
  | Palms against the sky | 692, 0.261 EV | 509, 0.139 EV | 0.205 EV | 13.1 % |
  | Steel gantry against the sky | 313, 0.131 EV | 223, 0.088 EV | 0.068 EV | 4.2 % |
  | Train at a station | 100, 0.083 EV | 43, 0.054 EV | 0.064 EV | 1.7 % |
  | Dusk sky over a heath | 77, 0.080 EV | 72, 0.057 EV | 0.249 EV | 10.7 % |
  | Motorbike under a neon sign | 55, 0.170 EV | 27, 0.090 EV | 0.240 EV | 0.3 % |

  In the dusk sky, the band above the horizon used to drop up to 0.08 EV
  below the sky above it. The three columns measured now rise towards the
  horizon. The pairs that remain lie on edges, such as palm fronds against
  the sky or window frames against a wall, where the transmission changes
  from place to place. They occur at −50 too (up to 0.21 EV, on window
  frames), and the bound does not touch them.

Other editors:

- darktable 5.6.2 (hazeremoval.c, read and run with darktable-cli): t =
  1 − strength × m, with m the guided-filtered haze estimate, and out =
  A + (I − A) / t, so negative strengths give t ≥ 1. Along a ramp on the
  prior's line, m = λ g, the slope of the output, (1 + |strength| λ A) / t²,
  is positive at every strength. Both editors therefore keep such a ramp
  ordered; CalibRaw now also keeps at least a quarter of the contrast. Run
  on four of the photos at −0.5 and −1, darktable keeps a clipped neon sign
  at white where CalibRaw greys it (item 11).
- RawTherapee (ipdehaze.cc, read, not run): Haze Removal clamps its strength
  to 0 to 1. Only Local Adjustments adds haze, by reflecting the removal
  (2 × input − dehazed). Not measured.
- Lightroom: its Dehaze is not documented, and it was not measured.

Parity cases: `scene/dehaze-added`, `scene/dehaze-added-legacy` (the same
edit as schema 6) and `scene/mask-dehaze-added` (a legacy global amount with
a new mask). The parity scene reverses by only 0.005 EV, and the fix moves no
8 × 8 square by more than 0.22 levels, well inside the test's 2. These cases
therefore catch a broken path, not a return of the reversal. The 148 existing
goldens are unchanged. Format fixture: `sidecar/negative-dehaze-v1.6`.

## 8. Blacks reaches the midtones (intended)

Blacks −100 darkens middle grey by 0.65 EV and −1 EV by 1.15 EV (parity
scene). Blacks +100 lifts middle grey by 0.05 EV. Both are the stated design: "At −100 the toe
darkens middle grey by about 0.63 EV" (tonemap.wgsl:675). No change planned.
If items 5 and 6 are retuned, check that the four controls still divide the
range consistently.

## 9. ~~Pale colours change hue in the default rendering~~ (dropped)

A measurement error. The first measurement read the scenes' Rec.2020 values
as linear sRGB; doing that on purpose reproduces its 8° mean hue difference.
Read correctly, the default edit keeps the chart's hue (0.067° mean
difference for colours inside sRGB) and its chroma, and grey stays neutral.

## 10. Lossy DNGs get black and coloured dots in their brightest areas (defect, in rawler)

`Bright 4k.dng`, a 674 × 1201 lossy DNG (Linear Raw stored as 8-bit JPEG),
renders with single pixels whose brightest channel collapses to near black
where the file holds white: 666 cyan, yellow, magenta or black dots along its
white areas, at every edit and with highlight reconstruction off. LibRaw and
both JPEG decoders (libjpeg, the `image` crate) read those pixels correctly,
for example (250, 251, 255); CalibRaw's decoded raster holds blue 0.0008
there.

Cause: rawler 0.8.0 applies a DNG's LinearizationTable with a random dither
between neighbouring entries (`LookupTable::new` and `LookupTable::dither`,
rawler src/bits.rs). For the last entry, the upper neighbour is the entry
itself, so the dither reaches `center + delta / 4`. This file's table ends
64952, 65535, so code 255 dithers up to 65680, and `pixel as u16` wraps
about half of those samples to 0–144 (0 to 0.002 of white).

Since rawler was adopted (`dfc7e47e`, 2026-09-19), so in 1.5.1 too. Of the
DNGs on the measuring machine only this one carries a linearization table;
the risk depends on the neighbouring table values, the codes present and
the dither sequence. A final entry of 65535 alone is insufficient.

Fix direction: saturate in `LookupTable::dither` (`pixel.min(65535)`), and
better, skip the dither at the table's ends. That is a change to rawler: report
it upstream, or patch it through `[patch.crates-io]` with a vendored copy, as
the repo does for wgpu. Re-check item 1's mean hues for this file once fixed;
the dots are too few to move them.

## 11. Negative Dehaze greys large bright areas (defect)

Found while checking item 7's fix on photos. A night photo of a motorbike
under a neon sign has a clipped white centre: its input is flat, at −0.44 in
log2 luminance, across 60 pixels of the measured row. Negative Dehaze draws
a grey disc there. At −50 the disc's centre ends up 0.25 EV darker than the
white near the sign's yellow border, and at −100 0.77 EV darker (0.65 EV
with item 7's fix, which does not act at −50). darktable 5.6.2 at −0.5 and
−1 keeps the sign at white.

Cause, inferred from the prior (the map was not read out on this photo):
the dark channel prior fails on surfaces coloured like the airlight, as He
et al. note. Inside a large white area the dark channel's window sees only
white, so the estimate says dense haze. Near the border the window takes in
the yellow's low blue channel and says thin haze. So one surface at one
depth takes different transmissions, and the added veil, dimmed to at most
the median + 2 EV, pulls the white far down where the haze reads dense.
darktable has the same prior but takes as its veil the mean of the brightest
pixels among the haziest, here the clipped sign itself (A0 = 1.00, 1.05,
1.00 in its working space, from its debug output). The sign therefore lies
at the veil and does not move. The same colour dependence likely draws the
faint ring left in a dusk sky at −100 where the orange glow begins; since
item 7's fix it no longer reverses there. darktable renders that sky within
0.35 EV of white, so this photo does not compare the two there.

Fix direction: open, to be researched. Removal already bounds itself where
the estimate is unreliable (`haze_removal_transmission`); added haze has no
such bound. A fix changes how existing negative edits render, so it needs a
legacy flag (schema 7 if it ships with item 7).

## Second check

At `f3ffc202`, before items 2 and 3 were fixed, every item was measured
again with a scratch crate outside the repository that renders through
`spawn_tiled_export` as the first check did, on the same synthetic scenes,
this time converting their Rec.2020 values to OKLab as Rec.2020.

- Item 1: bisected with `calibraw-develop-export` from a git worktree, then
  checked against the DNG's tags and Lightroom's embedded preview.
- Items 2 and 3: the tables reproduced; item 2's input chroma and item 3's
  worst pair were corrected. The fixes were checked on the same scenes, on
  every combination listed under each item, and for item 2 on an ISO 25600
  RAW.
- Item 4: the comparisons between the v1.5.1 and 1.6.0 builds were not
  repeated, and the comparison with the scene was withdrawn. The fix was
  measured on the encoding alone, offline, on the chart, the parity scene and
  23 photos.
- Items 5 to 8: the numbers were measured again and the tables
  updated; they differ from the first check by at most 0.05 EV.
- Item 9: reproduced as the conversion error and dropped.
- Item 7, after the second check: the table was measured again on a rebuilt
  probe scene, within 0.003 EV of the first check. The fix was checked on the
  probe scene, the parity scene, the chart, mixed legacy and new masks, tile
  sizes and 22 photos, and compared with darktable 5.6.2 run on four of
  them. Item 11 came up in those photos.
