# Image quality fixes after 1.6.0

Rendering problems found while checking an outside review (Codex and Qwen) of
1.6.0, verified by measurement, for the release after 1.6.0. Each item says
what is wrong, how much, where in the code, since when, and what a fix has to
respect. Items marked **decision** are not bugs until the intended behaviour
is chosen.

Measured on v1.5.1 and on 1.6.0 at `eab76329`. The only rendering change since,
in `708705c8`, skips lens profiles when no Lensfun database is installed, which
does not affect these results. Checked again at `f3ffc202` ([Second
check](#second-check)): items 1 to 3 are resolved, item 9 was a measurement
error, and the numbers below are the second check's where they differed.

## Priority

| # | Item | Kind | Since | Visible on real photos | Status |
| --- | --- | --- | --- | --- | --- |
| 1 | One DNG changes colour overall between 1.5.1 and 1.6.0 | intended | 1.6.0 | yes, the whole image | resolved: a white balance fix |
| 2 | Color Mixer Saturation −100 leaves pale colours tinted | defect | ≤ 1.5.1 | yes, when a band is desaturated | fixed, schema 7 |
| 3 | Color Grading Luminance reverses tones | defect | ≤ 1.5.1 | at strong settings, at any Blending for opposite adjacent wheels | fixed, schema 7 |
| 4 | sRGB output moves the hue of colours outside sRGB | refine | 1.6.0 | stage and LED light (as intended), saturated surfaces (slightly) | fixed |
| 5 | Whites reaches the midtones | decision | ≤ 1.5.1 | yes | open, recommended: narrow |
| 6 | Highlights reaches the midtones | decision | ≤ 1.5.1 | mildly | open, recommended: keep |
| 7 | Negative Dehaze reverses the brightest tones | defect, minor | ≤ 1.5.1 | in bright skies at −100, not at −50 | fixed, schema 7 |
| 8 | Blacks reaches the midtones | intended | ≤ 1.5.1 | revisit only with 5 and 6 | no change |
| 9 | ~~Pale colours change hue in the default rendering~~ | measurement error | | no | dropped |
| 10 | Lossy DNGs get black and coloured dots in their brightest areas | defect, in rawler | ≤ 1.5.1 | on DNGs with a linearization table ending at 65535 | open |
| 11 | Negative Dehaze greys large bright areas | defect | not checked | on a clipped neon sign, from −50 | open |

Items 2, 3, 5, 6 and 7 change how existing edits render, so each fix keeps
the old response for edits saved before it: a `legacy_*` flag per edit and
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
(`MASK_EFFECT_ID_SHIFT`). Fixes for items 5, 6 and 7 shipped in the same
release join schema 7 with a bit each (item 7: `LEGACY_DEHAZE`, bit 10); a
later release needs schema 8.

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
- Strong Color Grading Luminance no longer makes darker tones brighter than
  lighter ones. Edits saved before keep their look.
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

## 3. Color Grading Luminance reverses tones (fixed)

Strong wheel Luminance made darker tones end up brighter than lighter ones.
Minimum slope and largest reversal on the parity scene's ramp (v1.5.1 and
1.6.0 render the same):

| Wheels, Luminance | Blending 0 | 25 | 50 (default) | 75 | 100 |
| --- | --- | --- | --- | --- | --- |
| Highlights −100, Midtones −100 | −2.62, 0.89 EV | −0.89, 0.47 EV | −0.28, 0.15 EV | +0.03 | +0.22 |
| Shadows +100, Midtones +100 | −1.99, 0.65 EV | −0.57, 0.26 EV | −0.06, 0.02 EV | +0.20 | +0.36 |
| Shadows +100 with Midtones −100 | −6.06, 2.07 EV | −2.75, 1.59 EV | −1.55, 1.15 EV | −0.93, 0.76 EV | −0.55, 0.43 EV |
| Midtones +100 with Highlights −100 | −6.06, 2.07 EV | −2.76, 1.59 EV | −1.55, 1.15 EV | −0.93, 0.76 EV | −0.55, 0.43 EV |

Shadows −, Highlights + and Global never reverse. The first check had the
worst pair the wrong way round: Midtones +100 with Shadows −100 reverses no
more than Midtones +100 alone, because its gain rises with the input. A pair
whose gain falls from the darker wheel to the brighter one reverses at every
Blending.

Cause: `color_grade_tonal_weights` fades each wheel over
`width = mix(0.60, 2.80, blending)` EV, a smoothstep whose steepest slope is
1.5 / width, and Luminance is applied as `exp2(mixer_luminance_ev(...))` with
up to 1.20 EV up or 1.45 EV down. The output reverses where the gain falls
by more than width / 1.5 EV across a transition. Masks use the same function
(`apply_local_color_grading`).

Fix: Luminance takes its own weights (`color_grade_luminance_width`). A
transition whose gain falls is widened until it falls no steeper than 0.75 EV
per EV (`COLOR_GRADE_LUMINANCE_MAX_FALL`), so the ramp keeps a slope of at
least 0.25. Rising transitions, falls that are gentle enough already and the
colour shift keep the Blending width, so settings that never reversed render
bit-identically; at Blending 50 that is Highlights or Midtones down to about
−58 and Shadows or Midtones up to about +71 against a neutral neighbour. The
price of a strong fall is reach: Highlights −100 at Blending 0 now fades in
over 2.9 EV instead of 0.6 EV. Edits and masks of schema 6 and older with any
wheel Luminance keep the old response (`ColorGrading::legacy_luminance`,
`migrations/grading_luminance.rs`, `LEGACY_GRADING_LUMINANCE`).

Result: the smallest slope over every single wheel, adjacent pair and the
three-wheel peaks and valleys at ±100, Blending 0, 25, 50, 75 and 100 and
Balance −100, 0 and +100 is +0.246, with no reversal. Schema 6 edits render
bit-identically to before.

Parity cases: `scene/grading-luminance`, `scene/grading-luminance-legacy`
(the same edit as schema 6, which keeps its reversal) and
`scene/mask-grading-luminance`.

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

Reference: an Adobe-hosted community article on the tone controls places
Whites at about the 90–100 % levels, Highlights at 70–90 %, Shadows at
10–30 % and Blacks at 0–10 %. It also says they overlap and interact, and
Lightroom's controls are image-adaptive, so these are not exact targets.

Decide what Whites should move. A retune needs a legacy flag for edits and
masks with non-zero Whites.

Recommendation (until decided otherwise): narrow Whites. As it is, +100 is a
second Exposure slider: the top end cannot be brightened without the whole
photo, and Whites and Highlights overlap almost completely. Target at +100:
middle grey moves by about 0.15 EV or less, and most of the effect lies in
the top two stops up to the scene's white. Keep the mask's adaptation to the
scene's percentiles. Narrow negative Whites (−0.29 EV at grey) the same way,
for symmetry. Edits and masks saved before keep their response through the
legacy flag. If a Lightroom export of a grey ramp at Whites ±100 is at hand,
take the target from it instead: the reference ranges are approximate.

## 6. Highlights reaches the midtones (decision)

| Scene EV | 0 | +1 | +2 | +3 |
| --- | --- | --- | --- | --- |
| Highlights −100 | −0.13 | −0.80 | −1.33 | −0.84 |
| Highlights +100 | +0.10 | +0.59 | +0.49 | 0.00 |

Shadows and darker are untouched. The mask runs from the median − 0.60 EV to
the 95th percentile + 0.45 EV of the tone guide (tonemap.wgsl:217). Less reach
than Whites, but its −0.80 EV at +1 EV lands below the 70–90 % band of the
reference above. Decide together with item 5.

Recommendation (until decided otherwise): keep Highlights. It already acts as
a highlights control: shadows untouched, middle grey moved by 0.13 EV, the
strong effect above it, and −0.80 EV at +1 EV only at −100. It is among the
most used sliders, so a retune would split nearly every edit into an old and
a new response for little gain. Revisit only if narrowing Whites leaves a gap
between the two, and check then, with item 8, that the four controls divide
the range consistently.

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
any DNG whose table ends at 65535 is affected, such as the lossy DNGs
Lightroom writes.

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
