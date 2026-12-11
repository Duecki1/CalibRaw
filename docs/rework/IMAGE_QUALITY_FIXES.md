# Image quality fixes after 1.6.0

Rendering problems found while checking an outside review (Codex and Qwen) of
1.6.0, verified by measurement, for the release after 1.6.0. Each item says
what is wrong, how much, where in the code, since when, and what a fix has to
respect. Items marked **decision** are not bugs until the intended behaviour
is chosen.

Measured on v1.5.1 and on 1.6.0 at `eab76329`. The only rendering change since,
in `708705c8`, skips lens profiles when no Lensfun database is installed, which
does not affect these results.

## Priority

| # | Item | Kind | Since | Visible on real photos |
| --- | --- | --- | --- | --- |
| 1 | One DNG changes colour overall between 1.5.1 and 1.6.0 | investigate | 1.6.0 | yes, the whole image |
| 2 | Color Mixer Saturation −100 leaves pale colours tinted | defect | ≤ 1.5.1 | yes, when a band is desaturated |
| 3 | Color Grading Luminance reverses tones | defect | ≤ 1.5.1 | at strong settings with Blending ≤ 50 |
| 4 | sRGB output moves the hue of colours outside sRGB | refine | 1.6.0 | stage and LED light (as intended), saturated surfaces (slightly) |
| 5 | Whites reaches the midtones | decision | ≤ 1.5.1 | yes |
| 6 | Highlights reaches the midtones | decision | ≤ 1.5.1 | mildly |
| 7 | Negative Dehaze reverses the brightest tones | defect, minor | ≤ 1.5.1 | barely |
| 8 | Blacks reaches the midtones | intended | ≤ 1.5.1 | revisit only with 5 and 6 |
| 9 | Pale colours change hue in the default rendering | observation | ≤ 1.5.1 | unknown |

Items 2, 3, 5, 6 and 7 change how existing edits render, so each fix keeps
the old response for edits saved before it: a `legacy_*` flag per edit and
per mask, set by a migration in `crates/calibraw-core/src/migrations/` and
marked `migration: remove in v2.0.0`, as `mixer_and_shadows.rs` does for
Shadows and the mixer's Hue. Each fix adds a render-parity case and re-blesses
the goldens it is meant to change.

## Before shipping 1.6.0

- Find out whether item 1 is intended. If it is, say so in the release notes.
- Say in the release notes that colours outside sRGB, such as stage lights,
  neon and LEDs, render with different hues than in 1.5.1 (item 4).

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

## 1. One DNG changes colour overall between 1.5.1 and 1.6.0 (investigate)

`Bright 4k.dng`, a third-party DNG (an underwater scene), renders with teal
water in 1.5.1 and blue water in 1.6.0 at the default edit:

- 87.5 % of pixels differ by more than the JND; 61 % of coloured pixels move
  more than 5° in hue, by up to 70°.
- With 1.6.0's sRGB encoding replaced by 1.5.1's, 74 % of pixels still differ,
  so item 4 is not the cause.
- No other of the 78 photos changes like this: apart from item 4, every other
  photo has at most 1.4 % of its pixels above the JND.

Cause not traced. Commits since v1.5.1 whose messages fit: `3b7b15cd` (Fix wb
and neon lights), `80ed5b7c` (Fix linear dng highlights), `8bda39c9` (Fix
linear dng highlight pink), `723bd5a6` (Fix tone curve and fix float tiff),
`a3d739dc` (monochrome dng support). Bisect by rendering this file at each.

Done when the cause is known and the change is either confirmed as intended
or fixed. If it stems from a DNG feature (linear DNG, white balance tags,
profile), check other DNGs of that kind.

## 2. Color Mixer Saturation −100 leaves pale colours tinted (defect)

A band at Saturation −100 removes saturated colours completely but leaves pale
ones partly coloured. Setting all eight bands to −100, the usual Lightroom way
to grey, does not give a grey image.

Measured on the probe scene, output OKLab chroma (identical in v1.5.1 and
1.6.0):

| Input chroma | Blue −100, L 0.5 | Blue −100, L 0.7 | All bands −100 | Default |
| --- | --- | --- | --- | --- |
| 0.036 (blue) | 0.016 | 0.023 | 0.014 / 0.019 | 0.027 / 0.025 |
| 0.050 (blue) | 0.005 | 0.019 | 0.004 / 0.016 | 0.039 / 0.037 |
| 0.080 (blue) | 0.000 | 0.001 | 0.000 | 0.067 / 0.064 |
| 0.020 (red, L 0.5) | | | 0.015 | 0.023 |
| 0.020 (green, L 0.7) | | | 0.014 | 0.039 |

Global Saturation −100 gives 0 everywhere.

Cause: the band amount is multiplied by the sample's confidence
(view_transform.wgsl:409), which includes
`chroma_confidence = smoothstep(0.10, 0.62, relative_chroma)`
(view_transform.wgsl:157), with relative chroma `chroma / (0.028 + 0.095 L)`
(view_transform.wgsl:132). A pale colour therefore gets only part of −100,
and one below relative chroma 0.10 gets none.

With every band at the same value, band selection plays no part: the fade
alone keeps the tint. darktable's colour equalizer also protects low-saturation
pixels, but the outside review measured its −100 taking pale blues (chroma
0.012–0.035) to about 0. That was not reproduced here.

Fix direction: the fade protects hue shifts and positive saturation from
noise-driven band selection in near-neutral areas. Lowering chroma does not
amplify noise, so negative saturation can use a much narrower fade, or none,
while hue shifts and positive saturation keep the current one.

Done when all bands at −100 leave no pixel above OKLab chroma 0.005 on the
probe scene, a single band at −100 removes at least 90 % of the chroma of
colours it selects from relative chroma 0.10 up, and a flat, noisy,
near-neutral area of a high-ISO RAW shows no new blotches at −100. Needs a
legacy flag for edits with negative mixer saturation, globally and per mask.

## 3. Color Grading Luminance reverses tones (defect)

Strong wheel Luminance with low Blending makes darker tones end up brighter
than lighter ones.

Measured on the parity scene's ramp (identical in v1.5.1 and 1.6.0), minimum
slope and the largest reversal:

| Wheel and Luminance | Blending 0 | Blending 25 | Blending 50 (default) | Blending 75 |
| --- | --- | --- | --- | --- |
| Highlights −100 | −2.62, 0.89 EV | −0.89, 0.47 EV | −0.28, 0.15 EV | +0.03, none |
| Midtones −100 | −2.62, 0.89 EV | −0.89, 0.47 EV | −0.28, 0.15 EV | +0.03, none |
| Shadows +100 | −2.00, 0.65 EV | −0.57, 0.26 EV | −0.06, 0.02 EV | +0.20, none |
| Midtones +100 | −1.99, 0.65 EV | −0.57, 0.26 EV | −0.06, 0.02 EV | +0.20, none |
| Highlights −50 / Midtones −50 | −0.81, 0.22 EV | +0.05, none | none | none |
| Shadows +50 / Midtones +50 | −0.50, 0.11 EV | +0.22, none | none | none |

Shadows −, Highlights + and Global never reverse. At the default Blending 50,
Shadows reverses from +95 and Highlights from −79.

Cause: `color_grade_tonal_weights` (view_transform.wgsl:276) fades each wheel
over `width = mix(0.60, 2.80, blending)` EV, a smoothstep whose steepest slope
is 1.5 / width. The Luminance is applied as `exp2(mixer_luminance_ev(...))`
(view_transform.wgsl:334) with up to 1.20 EV up or 1.45 EV down
(view_transform.wgsl:215). The output reverses where
|ΔLuminance| × endpoint × 1.5 / width > 1. ΔLuminance is the difference between
the two wheels the ramp crosses, so Midtones +100 with Shadows −100 can double
it. Masks use the same function (`apply_local_color_grading`).

Fix direction: Shadows already bounds its gain by its ramp width so that the
ramp stays ordered (`min(2.2, 0.54 * (upper - lower))`, tonemap.wgsl, with the
comment "smoothstep has maximum slope 1.5 / width"). Either bound the
Luminance gain by the width and by the difference between adjacent wheels, or
give Luminance its own, wider weights than the colour shift.

Done when the grey-ramp slope stays at or above a chosen floor (for example
0.2) for every wheel and pair of adjacent wheels at ±100 and Blending 0 to
100. Needs a legacy flag for edits and masks with non-zero wheel Luminance.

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

Outside sRGB, 1.6.0 also stays less close to the scene's OKLab hue: 95 % of
those chart pixels lie within 13.9° of it, against 8.6° in 1.5.1.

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

Change in display luminance (EV), parity scene, 1.6.0 (v1.5.1 within 0.05 EV;
the probe scene within 0.05 EV):

| Scene EV | −6 | −4 | −2 | −1 | 0 | +1 | +2 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Whites +100 | +0.03 | +0.26 | +0.65 | +0.83 | +0.93 | +0.91 | +0.44 |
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
| Highlights −100 | −0.16 (probe −0.24) | −0.85 | −1.34 | −0.79 |
| Highlights +100 | +0.12 (probe +0.18) | +0.63 | +0.44 | 0.00 |

Shadows and darker are untouched. The mask runs from the median − 0.60 EV to
the 95th percentile + 0.45 EV of the tone guide (tonemap.wgsl:217). Less reach
than Whites, but its −0.85 EV at +1 EV lands below the 70–90 % band of the
reference above. Decide together with item 5.

## 7. Negative Dehaze reverses the brightest tones (defect, minor)

On the probe scene, with Exposure −3 so the bright end stays below white
(Dehaze runs before Exposure, so its decisions are unchanged), the largest
reversal at the bright end of the ramp is:

| Dehaze | −50 | −70 | −85 | −100 |
| --- | --- | --- | --- | --- |
| Reversal | none | 0.014 EV | 0.056 EV | 0.113 EV |

The reversal sits between +5.2 and +5.5 EV input. On the parity scene it is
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

Blacks −100 darkens middle grey by 0.63 EV and −1 EV by 1.11 EV. Blacks +100
lifts middle grey by 0.05 EV. Both are the stated design: "At −100 the toe
darkens middle grey by about 0.63 EV" (tonemap.wgsl:675). No change planned.
If items 5 and 6 are retuned, check that the four controls still divide the
range consistently.

## 9. Pale colours change hue in the default rendering (observation)

On the synthetic scenes the default edit changes pale colours' chroma, for
example red at input chroma 0.010 renders at 0.016. On the chart, output hue
differs from the scene's by 8° on average even for colours inside sRGB, in
both v1.5.1 and 1.6.0. Grey stays exactly neutral, so it is not a colour
cast. Not traced. Find the stage responsible and confirm it is intended.
