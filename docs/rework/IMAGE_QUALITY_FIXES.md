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
| 4 | sRGB output moves the hue of colours outside sRGB | refine | 1.6.0 | stage and LED light (as intended), saturated surfaces (slightly) | open |
| 5 | Whites reaches the midtones | decision | ≤ 1.5.1 | yes | open |
| 6 | Highlights reaches the midtones | decision | ≤ 1.5.1 | mildly | open |
| 7 | Negative Dehaze reverses the brightest tones | defect, minor | ≤ 1.5.1 | barely | open |
| 8 | Blacks reaches the midtones | intended | ≤ 1.5.1 | revisit only with 5 and 6 | no change |
| 9 | ~~Pale colours change hue in the default rendering~~ | measurement error | | no | dropped |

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
release join schema 7 with a bit each; a later release needs schema 8.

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

## 4. sRGB output moves the hue of colours outside sRGB (refine)

`3b7b15cd` (Fix wb and neon lights) replaced the sRGB output encoding's
constant-OKLab-hue chroma compression with an ACES-style compression of each
channel's distance from the neutral axis (color.wgsl:178-275, used by
profile.wgsl:246; CPU mirror `display_linear_rec2020_to_srgb`,
color_profile.rs:598; other output spaces in output_color.rs). Its comment
gives the reason: near sRGB blue, a constant-hue map is ill-conditioned, and
noise around a neon blue flipped pixels between saturated blue and dull teal.
The per-channel compression does not hold hue.

On synthetic scenes, same settings, v1.5.1 against 1.6.0:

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

The first measurement also compared each version's hue outside sRGB with the
scene's (95 % of those chart pixels within 13.9° in 1.6.0, 8.6° in 1.5.1).
That comparison read the scene as linear sRGB, so it is withdrawn until
measured again; the comparisons between the two versions above stand.

Goal for the fix: keep 1.6.0's deep blue for stage and LED light and its
stability against noise, and reduce the hue change of saturated surfaces,
mainly cyan, yellow and green, under Saturation and Vibrance. This is a
design task, not a revert. The output encoding applies to every export
without a per-edit flag, so its next change again changes existing exports
and goes into the release notes. Change the WGSL and the CPU mirrors
together, keep look_lut.wgsl's indexing comment true, and re-bless.

Done when the two concert photos keep their blue beams, noise on a neon blue
does not flip between blue and teal, and the chart's coloured pixels above 5°
at Saturation 0 drop well below 15 %.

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

## 6. Highlights reaches the midtones (decision)

| Scene EV | 0 | +1 | +2 | +3 |
| --- | --- | --- | --- | --- |
| Highlights −100 | −0.13 | −0.80 | −1.33 | −0.84 |
| Highlights +100 | +0.10 | +0.59 | +0.49 | 0.00 |

Shadows and darker are untouched. The mask runs from the median − 0.60 EV to
the 95th percentile + 0.45 EV of the tone guide (tonemap.wgsl:217). Less reach
than Whites, but its −0.80 EV at +1 EV lands below the 70–90 % band of the
reference above. Decide together with item 5.

## 7. Negative Dehaze reverses the brightest tones (defect, minor)

On the probe scene, with Exposure −3 so the bright end stays below white
(Dehaze runs before Exposure, so its decisions are unchanged), the largest
reversal at the bright end of the ramp is:

| Dehaze | −50 | −70 | −85 | −100 |
| --- | --- | --- | --- | --- |
| Reversal | none | 0.013 EV | 0.058 EV | 0.119 EV |

The reversal sits near +5.5 EV input. On the parity scene it is
0.005 EV at −100. It depends on the scene and stays small.

Cause: added haze maps a pixel to `veil + (rgb − veil) × clamp(t, 0.33, 0.7)^(−amount)`
(haze.wgsl:467-471). There `t = slope × guide + offset` per haze cell
(`haze_estimate`), the guide being the pixel's luminance relative to the
airlight, and the slope may reach ±2 (haze_analysis.wgsl:115, fitted in
`haze_guide_coefficients`, :492). Above the veil, the output only rises with
the guide g while t + (g − veil) × slope ≥ 0.

Fix direction: for negative amounts, bound the slope per pixel by that
condition, or evaluate t at the cell's mean guide. Done when the probe
scene's bright end stays ordered at −100. Needs a legacy flag for edits and
masks with negative Dehaze.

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
- Item 4: the comparisons between v1.5.1 and 1.6.0 were not repeated; only
  the comparison with the scene was withdrawn.
- Items 5 to 8: the numbers were measured again and the tables
  updated; they differ from the first check by at most 0.05 EV.
- Item 9: reproduced as the conversion error and dropped.
