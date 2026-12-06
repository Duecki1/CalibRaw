# GPU shader speed plan

Written 2026-12-06 from an outside review, checked claim by claim against
the code. Only findings that hold in the current code are listed here. Each
step states whether it keeps the output bit-identical, what backs its rank,
and what checks it.

Rank order: measured cost first, then how many edits it reaches, then how
safe it is. Steps 1–5 keep the numbers (step 4 needs a parity check). Steps
6–10 need timings or a decision before any code changes.

Every step follows the [shader stability rules](../DEVELOPMENT.md#shader-stability),
runs the render-parity cases named in it, and ends with the checks in
AGENTS.md. Time with `CALIBRAW_GPU_STAGE_TIMING=1` (desktop, CLI) or
`--ez de.duecki.calibraw.GPU_STAGE_TIMING true` (Android), interleaving
before and after runs because of heat.

## 1. Capture deconvolution in workgroup memory (exact)

This is EXPORT_SPEED_PLAN.md item 10, still open. It moves to the top here
because nothing else here has measured costs as large.

- **Cost today:** `capture_blur` (capture_deconvolution.wgsl) reads up to 69
  taps of a disk of radius 4.5. Each tap loads a whole RGBA32F texel to use
  one channel, and every pixel computes 5 `exp` again. It runs twice per
  Richardson–Lucy iteration (`capture_divide`, `capture_multiply`).
- **Measured:** 43% of a Pixel 7 Pro default export (divide 4.1 s, multiply
  3.7 s); 70 s of a 131 s export on the Tab M11.
- **Change:**
  - Load the workgroup's 8×8 block and a 4 px apron (16×16) of the one
    channel into `var<workgroup>`, with the same clamping as `capture_read_at`.
  - Build the 5-entry Gaussian table once per workgroup when the whole block
    lies more than 8 px from the image edge (sigma is the same there). Keep
    the per-pixel path near the edge (`capture_sigma_at`).
  - Keep tap order, the radial cutoff and the iteration count.
- **Exactness:** same weights summed in the same order.
- **Checks:** `capture-sharpening*` and `highlights-capture-sharpening`
  parity cases; Pixel or M11 export timing of `capture_divide` and
  `capture_multiply`.
- **Risk:** banded dispatch. Barriers need every invocation, so replace the
  early return with a guard, as `preview_histogram.wgsl` does. The entry
  points read the dispatch band (`dispatch_id`), which
  `banded_entry_points_offset_their_invocations` checks.

## 2. Lens Blur gather: skip unused spread work (exact)

- **Cost today:**
  - `gather_defocus` (mask_effects/defocus.wgsl) calls
    `defocus_spread(aperture, grid_offset, nominal, point)` for every tap
    with a source.
  - Its result is used only as `nominal_spread * max(may_show - source.w, 0)`
    in `defocus_side_scatter`, so it adds nothing when neither side may
    show more than its source holds (`extra.z <= front.w && extra.w <= back.w`).
  - Below `DEFOCUS_LATTICE_RADIUS` (3 texels), each `defocus_spread` call
    loops over a whole kernel lattice, so the small bins pay the most.
  - `defocus_point` is computed per tap, but only the Cat's Eye kernel reads it.
  - The focus gather (`defocus_focus_spread` near the end of the file)
    computes its nominal spread even when `source.visible <= source.alpha`.
- **Measured:** Lens Blur is about 80% of a Draft frame on a Pixel 7 Pro
  (PROCESSING_SPEED_PLAN.md §2.1). `gather_defocus` dominates S25 fitted
  previews (125 ms). How many taps the skip affects is unmeasured.
- **Change:**
  - Compute `nominal_spread` only when `extra.z > front.w || extra.w > back.w`.
  - Compute `point` only for `DEFOCUS_SHAPE_CATS_EYE`.
  - In the focus gather, compute the nominal spread only when
    `source.visible > source.alpha`.
- **Exactness:** the skipped value is multiplied by zero, and the results are
  finite, so each sum is unchanged.
- **Leave out:** the outside review also swapped `length(offset) > reach` for
  a squared comparison. That can flip taps exactly on the boundary, so it is
  not exact; time it separately if at all.
- **Checks:** `lens-blur`, `lens-blur-depth`, `lens-blur-even`,
  `lens-blur-glow`, `depth-effects`. Time a Draft drag on a phone.

## 3. Blur: store the first stage's amount once per pixel (exact)

- **Cost today:**
  - Stage 0 (`mask_blur_diffused_at`, mask_effects/blur.wgsl) calls
    `mask_blur_stage_amount` for each of its 24 neighbour taps, plus once for
    the centre (`apply_mask_blur_stage`).
  - Each call loops over every mask slot, samples the mask and runs `pow`.
  - Stages 1–4 already read their amount from alpha, stored by the previous
    stage.
- **Change:**
  - `copy_scene_effects_node` (creative_effects.wgsl) always runs before
    stage 0 when Blur is active. It now writes alpha `1.0`, and only the Blur
    stages read that alpha.
  - Store `mask_blur_stage_amount(pos, 0)` there instead, and read it in
    stage 0 like the other stages.
  - A tap outside the texture (`clamp_pos(tap) != tap`) must still compute
    its amount. Its colour is clamped but its mask weight is read at the
    unclamped position, so the clamped pixel's stored amount would differ.
- **Exactness:** the same function at the same position.
- **Checks:**
  - The copy pass now reads Blur parameters. Confirm `output_parts.rs`
    classifies them in the Scene part, which `inputs_left_out_of_a_part_are_not_read_by_it` checks.
  - `blur` parity case; a Blur-mask drag timed on a phone.

## 4. Edge Glow and Neon: share the 5×5 samples (near-exact, parity decides)

- **Cost today:** `luminous_edge_profile` (mask_effects/edge_glow.wgsl) and
  `neon_edge_profile` (mask_effects/neon.wgsl) evaluate 9 Sobels of 8 samples
  each: 72 samples, each a manual bilinear read of 4 texels (288 loads per
  pixel). All of them lie on one 5×5 grid of spacing `width`: 25 samples,
  100 loads.
- **Change:** take the 25 samples once and compute the 9 Sobels from them, in
  the same halo order and with the same weights (0.05 diagonal, 0.1 edge).
- **Exactness:** not guaranteed. Today a neighbour's tap sits at
  `(p ± w) ± w`, the shared grid at `p ± 2w`. With a fractional `width`, f32
  can round these differently, which moves the bilinear weights by an ulp.
  Run `edge-glow`, `neon` and `neon-scene-light` unblessed:
  - if they pass, ship it;
  - if they differ, show the differences and re-bless only on approval,
    saying so in the change.
- **Not affected:** `accumulate_contours` uses a single Sobel per sample.

## 5. Tone guide: workgroup-local histogram (exact)

- **Cost today:**
  - `tone_guide_prepare` (tone_analysis.wgsl) does one global `atomicAdd`
    into 256 bins for every pixel inside the histogram bounds.
  - The bounds also limit the map accumulators, so the Lens Blur map, Glow
    map and final-tile passes add to the histogram too, though only the tone
    prepass reduces it (PROCESSING_PERFORMANCE_AUDIT.md).
- **Measured:** "tone guide" took 0.7 s in the Glow prepass and 0.9 s in the
  final tiles on a Pixel 7 Pro (EXPORT_SPEED_PLAN.md), and 0.585 s of 60 s
  tone analysis on the M11. How much of that is atomics, and how much is
  reading the profiled scene, is unknown; time it on Adreno, where atomics
  contend most.
- **Change:**
  - Count into `var<workgroup>` bins, as `preview_histogram.wgsl` does, and
    flush the non-zero bins once per workgroup. Replace the early return with
    a guard so every invocation reaches the barriers.
  - As a separate step, skip the histogram in passes that do not reduce it,
    without changing the bounds the accumulators read.
- **Exactness:** integer sums in any order are equal.
- **Checks:** `banded_entry_points_offset_their_invocations` (the entry
  point is banded; `local_invocation_index` is allowed), tone-reading parity
  cases (`bayer-profile-tone`, `default`, `curves`), and an export with a
  tone consumer.

## 6. Detail pyramid levels 5–6: filter only Clarity (exact, measure first)

- **Cost today:** `store_detail_pyramid_level` (detail_scale_space.wgsl)
  filters all three chains with a 25-tap bilateral at every level. At levels
  5 and 6 (≥ `DETAIL_PYRAMID_TEXTURE_LEVEL_COUNT`), `detail_texture_channel`
  discards the y and z results, so 50 of 75 `exp` are wasted.
- **Doubt:** each level is its own entry point with a constant `level`, so a
  driver that inlines may already drop the dead lanes. Time `build_detail_level_5`
  and `_6` with Clarity set before changing anything.
- **Change:** at those levels, filter x only; store `previous.y/z` as now.
- **Checks:** `detail`, `detail-legacy`.

## 7. Chromatic aberration in workgroup memory (exact, needs a parity case)

- **Cost today:** for every pixel of the RAW stage, `ca_green_laplacian`
  (chromatic_aberration.wgsl) reads 13×13 taps at native resolution and
  `ca_window` reads 15×15 taps. The RAW stage runs once per export tile
  (`RawStageStore`), and in previews only when a RAW setting changes.
- **Change:** load each pass's block and apron (8×8 plus 6 or 7 px) into
  workgroup memory, keeping tap order.
  - The outside review proposed separable passes instead. Those need about
    13 float moments per pixel in new textures, against the no-more-memory
    decision in EXPORT_SPEED_PLAN.md. They also lose the centre-relative
    differences that keep the moments precise, so they would change the output.
- **Before:** no render-parity case enables chromatic aberration removal.
  Add one under `data/render-parity/bayer/` and bless it on the current code
  first. Then time both passes on a phone; build this only if they matter.

## 8. Tone-stage accumulators (measure first)

These findings are true, but no measurement yet shows they matter:

- Each prepass evaluates `profiled_scene_at` on its own. It costs film
  positive, camera matrix, gamut compression, the DCP hue/sat map (two maps
  for dual-illuminant profiles) and the negative-gamut map. Every pixel goes
  through it in `tone_guide_prepare`, `accumulate_haze` and
  `accumulate_image_lights`; `accumulate_scene_working_image` adds about 15
  pixels per bake texel, and `accumulate_contours` 9 per lattice sample.
  Sharing it needs a full-size texture (memory) or one pass over grids of
  different sizes.
- `accumulate_image_lights` keeps `array<vec4<f32>, 16>` and
  `accumulate_contours` keeps `array<f32, 96>`, both indexed at runtime,
  which can spill to scratch memory on Mali and Adreno. Each runs one
  thread per grid cell (160 or 64 cells on the long edge), which serially
  covers about 1,400 pixels on a 6000 px photo.

The M11 measured Glow cell accumulation at 0.122 s, so the accumulators may
be cheap. Time each of these entry points in an export with Fog, Relight,
Neon and Dehaze on Adreno and Mali. Act only on one that shows up, and only
in a form that keeps memory and output.

## 9. Draft paths for long-tap blurs (decision needed)

- **Max tap counts per pixel:**
  - Motion Blur and Radial Blur: 432 taps, 4 loads each.
  - Tilt-Shift: 312 taps.
  - Light Rays 2D: 192 taps, 3 mask samples each.
- Only Lens Blur has `draft: true` today.
- The radius goes through `mask_focus_blur_radius`, which scales with
  processing resolution, so a fitted preview takes a fraction of the maximum.
  Large and zoomed previews (tablet, desktop) take the most.
- AGENTS.md lets a Draft path coarsen detail but never the look. Fewer taps
  along a long streak show steps, which may count as a change of look.
- **Before:** time a drag at maximum settings on a zoomed tablet preview, and
  decide with the user whether a capped tap count is acceptable during drags.

## 10. Scene bake and view transform (lowest, measure first)

- **Scene bake** (scene/), part of ROADMAP's "Depth effects performance
  pass". All of this work is sparse:
  - `bake_scene_focus_samples` blurs gradients over 13×13 taps (676 loads,
    676 `sqrt`), but only at edge-peak texels.
  - `bake_scene_coverage` runs an 81-tap two-means 5 times (405 loads and
    `log`) and a 169-tap sky model, but only on band texels.
  - `bake_scene_sky_colours` takes about 220 samples into an
    `array<f32, 81>`, only on sky-outline texels.
  - Full-texture separable passes could cost more than this sparse work.
    Time the bake stages first.
- **View transform:**
  - `stabilized_mixer_sample` and `monochrome_mix_colour`
    (view_transform.wgsl) convert 24 neighbours to OKLab per pixel.
  - `compress_display_brightness_srgb` (color.wgsl) converts to OKLab and
    probes the knee for every pixel.
  - A skip for colours deep inside the cube is exact only with a proven
    bound that the 11% knee probe also fits. Derive that bound before
    writing code.
  - A 3×3 Draft mixer would change the smoothing, which needs the same
    decision as step 9.
