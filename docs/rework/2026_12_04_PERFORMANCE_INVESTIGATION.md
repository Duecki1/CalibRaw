# Performance investigation and plan, 2026-12-04

Investigated at `a1ece7c3` on the machine that produced the reported session
log: Surface laptop, Intel Core i5-1135G7 (4 cores, 8 threads), Intel Iris Xe
(TGL GT2, `IntegratedGpu`), Mesa 26.2.6 ANV on Vulkan, 7.7 GiB RAM shared with
the GPU. See [Implemented](#implemented) for P1–P3 and the interaction changes
from P9.

The earlier [performance audit](../PROCESSING_PERFORMANCE_AUDIT.md) was measured
on an RTX 4070 Ti. On this integrated GPU the ranking is different. The
largest costs here are driver shader compilation, the Lens Blur gather over
padded tiles, the RAW stage repeated in every export pass, and preview graphs
sized as if the GPU had its own memory.

## Evidence

### Sources

- The app's own diagnostics: `~/.config/calibraw/diagnostics/session.log`
  (revision `e68f7965`, 4695 lines, the session that was reported) and
  `previous.log` (1.5.0).
- A release build of `calibraw-develop-export` from this checkout, with thin
  LTO off to save build time, run against the two photos in the log. Their
  sidecars were copied with only lens correction switched off, because this
  checkout has no local Lensfun build (`docs/DEVELOPMENT.md`). The tile passes,
  masks, effects and programs are the same. Lens correction adds the geometry
  resampling tail; its in-app cost comes from the session log.
- Each run used GPU stage timing (`CALIBRAW_GPU_STAGE_TIMING=1`). For cold
  compiles the runs used `MESA_SHADER_CACHE_DISABLE=true` and no program cache.
  The generic and set programs were compared with
  `CALIBRAW_GPU_COMPILE_PROBE=specialized`.

```sh
CARGO_TARGET_DIR=$SCRATCH/target CARGO_PROFILE_RELEASE_LTO=false \
  CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo build --release --locked -p calibraw-cli --bin calibraw-develop-export
MESA_SHADER_CACHE_DISABLE=true CALIBRAW_GPU_STAGE_TIMING=1 \
  RUST_LOG=calibraw_core::diagnostics=info \
  $SCRATCH/target/release/calibraw-develop-export --input DSC04166.ARW \
  --sidecar DSC04166.nolens.calibraw --output out.jpg
```

### Photos and edits

| Photo | Size | Edit |
| --- | --- | --- |
| `DSC04166.ARW` | 4688 × 7028 Sony | Bloom Glow, depth Lens Blur, one AI Subject mask |
| `UWU05122.ARW` | 7028 × 4688 Sony | Lens Blur, Fog, Relight (global); Bloom on a Background mask; two gradient masks; rotation and perspective |

### Where the time went in the session log

| What | Time | Where |
| --- | ---: | --- |
| Open `UWU05122` (worker total) | 26.86 s | of which 21.53 s compiling the all-effects `apply_creative_effects` on `calibraw-decode-preview` |
| Open `DSC04165`, first in the session | 11.74 s | `apply_view_node` 5.92 s, `apply_scene_tone_node` 1.79 s, serial |
| Program compilation in the whole session | 47.8 s | 102 compiles; the slowest are listed below |
| Compiles on the UI thread | 1.93 s | `apply_local_scene_tone_node` 1.35 s (a freeze), Glow and capture programs |
| Export `DSC04166` | 26.4 s | 6.5 s waiting for `apply_view_node` to compile, first tile after 14.2 s, 6.1 s geometry tail |
| Lens Blur on the 3385 × 2258 preview | refused 5× | needs 1479 MiB, more than half of the 887–1278 MiB free; the preview renders without Lens Blur and shows an error dialog |
| Zoom 2.28 | refused | the 4204 × 3172 crop needs 844 MiB of 913 MiB free; "Preview failed" dialog |
| Exposure drag with Lens Blur | 0 batches in 1.14 s | "GPU judged fast" from an older median of 31 ms |
| GPU work queued from the UI thread | up to 1048 ms | `GPU chunk ran up to` lines on `main` |

Slowest compiles of the session (s). The preview and export variants of the
same program are separate driver compiles: preview programs use 16-bit work
textures, export programs 32-bit, so their SPIR-V differs.

| Program | Preview | Export |
| --- | ---: | ---: |
| `apply_creative_effects`, every effect | 21.53 | — |
| `apply_view_node` | 5.92 | 6.51 |
| `apply_scene_tone_node` | 1.79 | 1.68 |
| `apply_local_scene_tone_node` | 1.35 (UI thread) | 1.40 |
| `bayer_rcd_output` (prefetch) | 1.75, 0.88 | 0.26 |

### Compilation: what the driver costs

With Mesa's disk cache warm, every program compiled in 1–2 ms, including with
an empty CalibRaw program cache. WGSL to SPIR-V translation (naga) is therefore
negligible. All of the time above is the Intel backend compiler, paid
whenever a program's SPIR-V is new. That happens on the first sessions after
every release, and after every development build that touches a shader. The
log's previous session was 1.5.0, so this session recompiled everything.

Cold export compiles (Mesa cache disabled, CLI):

| Export | Programs | Compile total | Largest |
| --- | ---: | ---: | --- |
| `DSC04166` | 57 | 9.5 s | `apply_view_node` 4.24 s |
| `UWU05122`, current rule | 60 | 25.1 s | all-effects `apply_creative_effects` 15.62 s |
| `UWU05122`, set program | 60 | 14.1 s | `apply_creative_effects effects=0x110800` 4.68 s |

### Generic and set creative programs on Intel

`UWU05122` has Fog and Relight, two per-slot creative effects. Because of that,
`EffectSet::has_several_creative_slot_effects` sends it to the program that
holds every effect ([effect_programs.rs:93](../../crates/calibraw-gpu/src/pipeline/gpu/effect_programs.rs),
checked at line 299). That rule was measured on an Adreno 830, where the set
program compiled worse. On this Iris Xe it is worse on both counts:

| `UWU05122` export | All effects | Set program |
| --- | ---: | ---: |
| Compile (cold) | 15.62 s | 4.68 s |
| `apply_creative_effects`, final tiles (GPU) | 4966 ms | 2971 ms |
| Whole export (cold) | 64.7 s | 51.4 s |

The two JPEGs are byte-identical (SHA-256 `b69d4dc6…`).

### Export GPU time by pass (warm, CLI, no lens correction)

| Pass | `DSC04166` | `UWU05122` (set program) |
| --- | ---: | ---: |
| Tone prepass | 3.02 s | 3.13 s |
| Lens Blur map prepass | 3.76 s | 4.57 s |
| Glow map prepass | 7.80 s | 6.69 s |
| Final tiles | 19.20 s | 14.87 s |
| Wall time | 39.3 s | 51.4 s (13 s of it cold compiles) |

What these passes contain:

- **The RAW stage runs in all four passes.** It is roughly the whole tone
  prepass (about 3 s), mostly `color_denoise_scale_1..32` (about 1.3 s), the
  demosaic finish (0.4 s) and RCD. The other three passes repeat it. The scene
  is kept only where `gpu_working_set_is_limited()` holds, which is false on any
  computer ([streaming.rs:238](../../crates/calibraw-gpu/src/pipeline/export/streaming.rs)).
  The comment there says copying costs more than the RAW stage, which was true
  on the RTX 4070 Ti. On an integrated GPU the copy is a memcpy in the same RAM,
  and the RAW stage costs 2.6–3 s per pass.
- **`gather_defocus` dominates final tiles.** It took 11.19 s of 19.20 s for
  `DSC04166` and 4.53 s for `UWU05122`, plus `composite_defocus` at about
  2.0 s. Final tiles gather over the whole padded tile: 1888² px for a 1024²
  core at halo 432, 3.4× the core. The narrower `DefocusRead::Pixels` exists but
  only the Glow map prepass uses it
  ([defocus.rs:206](../../crates/calibraw-gpu/src/pipeline/gpu/defocus.rs)).
- **`bake_scene_air_light` repeats.** It costs about 540 ms in each of three
  passes for `UWU05122`. It reads the full-image scene bake and the lights, not
  the photo's colours.
- **`tone_guide_prepare` repeats.** It costs 0.17–0.57 s in each pass (the
  audit's histogram/guide split).

### CPU gaps in the export

- **Masks are rasterized per tile, on the export thread.** In the session log
  each Glow prepass tile spends about 60 ms between the "Export step" line and
  its first GPU submission, rasterizing the AI Subject mask. The GPU is idle
  for that time. It is repeated for the Lens Blur map, Glow map and final
  passes. The `mask upload` clock reads 2.0 s (`DSC04166`) and 5.5–5.7 s
  (`UWU05122`, three masks)
  ([streaming.rs:1019](../../crates/calibraw-gpu/src/pipeline/export/streaming.rs)).
- **The geometry tail waits on every dispatch.** In the app, with lens
  correction, the tail took 6.1 s for 110 bands of 64 rows. Each band ran
  2–6 ms on the GPU but took about 55 ms of wall time. `dispatch_region`
  submits and then waits for every dispatch
  ([geometry_resample.rs:434](../../crates/calibraw-gpu/src/pipeline/gpu/geometry_resample.rs)),
  so `resample_geometry`'s one-band pipelining never overlaps CPU and GPU.
  Sharpening and encoding alone cost 1.8 s (`output rows`, CLI).
- **The export thread clocks misattribute waits.** Paced submissions wait in
  whichever bucket encodes next. For the same work, `RAW stage` read 6.84 s in
  one run and 0.16 s in the other. The clocks cannot rank CPU work until pacing
  waits get a bucket of their own.

### Preview memory on a shared-memory GPU

- **The desktop preview renders at 150% of screen pixels.** At Max it renders
  1.5× screen pixels per axis
  ([preview_state.rs:159](../../crates/calibraw-ui/src/app/preview_state.rs)),
  because integrated GPUs are not "constrained memory"
  ([caps.rs:157](../../crates/calibraw-ui/src/platform/caps.rs)). The 2095 px
  wide canvas got a 3385 × 2258 preview: 7.6 MP, 2.25× the screen's pixels.
- **Lens Blur is sized only at admission.** Its textures cost about 190 bytes
  per preview pixel there (bins 0–1 at level 0, 10 RGBA16F slab layers plus
  mips). On Linux an integrated adapter has no admission limit and no budget
  sizing. Each reservation is only compared with half of `MemAvailable`
  ([resources.rs:736](../../crates/calibraw-gpu/src/pipeline/gpu/resources.rs)).
  When that check fails, the effect is dropped from the preview and a dialog
  is shown.

| Preview | Lens Blur, Final | Lens Blur, Draft levels |
| --- | ---: | ---: |
| 3385 × 2258 (Max, 150%) | 1479 MiB | 502 MiB |
| 2257 × 1505 (100%) | 645 MiB | 220 MiB |
| 1692 × 1129 (interactive) | 349 MiB | 120 MiB |

These figures come from the formula in `DefocusLocal::reserved`. The first one
matches the logged 1479.1 MiB exactly.

- **The zoom crop is not sized to the budget.** The visible region was about
  2958 × 2066 source pixels; the effects' processing halo added the rest of the
  4204 × 3172 crop. The crop is planned without the budget, refused, and
  reported as a failure instead of being retried smaller.
- **The drag decision uses a stale median.** The interactive decision uses the
  median of earlier batches
  ([interactive_preview.rs:117](../../crates/calibraw-ui/src/app/interactive_preview.rs)).
  After switching to a Lens Blur photo it still said "fast" (31 ms), while each
  render took about a second.
- **Up to 12 chunks can queue from the UI thread.** The UI thread may queue
  `MAX_IN_FLIGHT` = 12 chunks of about 100 ms
  ([work.rs:258](../../crates/calibraw-gpu/src/pipeline/gpu/work.rs)). On a GPU
  shared with the compositor, frames wait behind up to about 1 s of compute.
  The "ran up to" figure is submit-to-done latency, queue included.

### Opening a photo (CPU, `UWU05122`)

The steps before the GPU graph run in series on the decode thread:

| Step | Time |
| --- | ---: |
| Sidecar lookup (1.4 MB JSON) | 0.07 s |
| LibRaw unpack | 0.86 s |
| Mosaic materialization | 0.28 s |
| Lensfun CFA TCA | 0.52 s |
| Highlight analysis | 0.28 s |
| Proxy | 0.24 s |
| Lateral CA measurement (three times) | 0.16 s in total |
| **Total** | **about 2.5 s** |

Program compilation starts only afterwards, although the sidecar already says
which programs the edit needs. The neighbour prefetch starts as the open
finishes. It decodes, corrects and compiles neighbours while the DPI preview is
being rebuilt and the first edits arrive, on 4 cores and a shared GPU.

### Program cache

The persistent Vulkan pipeline cache is 50.7 MB. One export's programs fill
2.9 MB. Entries from every earlier build stay, because the schema key is fixed
(`wgpu29-v1`, [gpu_cache.rs:14](../../crates/calibraw-gpu/src/pipeline/gpu_cache.rs)).
The whole file is read at startup and rewritten after each set compile, Export
tab compile-ahead and export. A 7.4 MB cache under the old `~/.cache/auraw` name
is still on disk.

These programs compile with `cache: None`: scene bake, lights, Remove,
geometry resampling, clipping and histogram. That costs nothing on Mesa, which
has its own disk cache, but it does on drivers without one.

## Follow-up on “Preparing tiled export”

Investigated on branch `performancewin` at `4cee61ee`. The UI sets this
status at export start. The worker first reports tile progress after it has
read back a final tile. In between, it can find the geometry footprint,
prepare the highlight model, build the export graph and compile programs,
analyse tone across **every tile of the source photo**, build separate
full-image Lens Blur and Glow maps when needed, and render the first final
tiles. The readback is pipelined. A crop can therefore have a long
preparation interval even when it needs very few final tiles.

- On an RTX 4070 Ti (Linux Vulkan, driver 620.73.04), a 35-tile JPEG export
  of the 7028 × 4688 `UWU05122.ARW` with its geometry, lens correction and
  Highlights +57, and its mask effects disabled, reported the first tile
  after 1.690 s. Graph setup took 1.441 s, including 1.181 s in program
  compilation. Repeating in a fresh CLI process with warm driver caches
  gave 0.529 s to first tile, 0.271 s graph setup, 0.101 s queuing the tone
  prepass and 1.839 s for the export worker. First-tile time here starts
  inside tile streaming, after the geometry footprint. The UI starts its
  clock earlier.
- The current export also runs the whole-photo tone prepass for neutral
  edits. Shader inspection found that global Highlights, Shadows and Whites
  read the guide and percentiles. Mask Contrast reads the median, and Dehaze
  and scene effects can need full-image data. Exposure by itself has no such
  dependency. A fast path must establish that an edit has no consumer before
  omitting the prepass.
- The export now checks those consumers before analysing the source photo
  and building the final tile's tone guide. In the 35-tile JPEG above with
  Highlights set to zero, warm first-tile times on the RTX were 0.524–0.606 s
  before and 0.420–0.426 s after. The first run of the new binary took
  1.606 s with program compilation. On software Vulkan, the 1312 × 736
  input crop went from 2.702 s to 1.470 s. JPEGs matched byte for byte
  before and after on each backend. Restoring Highlights +57 kept the
  prepass, reproduced the baseline JPEG and took 0.530 s to first tile on
  the RTX. These are CLI measurements of the streaming interval.
- With all of the original sidecar's effects enabled, the earlier two-tile
  software-Vulkan measurement still had distinct Lens Blur and Glow
  prepasses. Narrowing the final gather (P3) speeds final rendering. Those
  preparatory passes still run.
- On software Vulkan, keeping the RAW scene from tone analysis also lets
  the two effect-map passes and final tiles reuse the demosaic and Remove
  result. On the same two-tile Lens Blur and Glow crop, the first two runs
  went from 23.68–28.00 s to 14.11–14.66 s to first tile. All four PNGs
  matched. The store held 47.7 MiB and process peak RSS rose by about
  47 MiB. This option requires an active full-image Lens Blur or Glow map
  on shared-memory desktop GPUs, a reading of available RAM, and room in
  both the existing intermediate budget and one eighth of available RAM.
  A further before/after pair took 20.18 s and 15.60 s to first tile.
  The export thread spent 2.59 s rerunning the RAW stage before the change.
  With reuse it spent 0.027 s reading and 0.081 s uploading the stored scene.
  This desktop path currently has live RAM readings on Linux. Android already
  reused the scene when its budget allowed. Windows and macOS use the
  tone-analysis shortcut, with desktop scene reuse disabled there.
- On the RTX, the complete 35-tile edit with all its masks produced identical
  6537 × 4361 16-bit PNGs before and after the preparation changes. It still
  requires both effect maps and the full tone analysis. Its first tile took
  6.59–9.16 s across these two runs, with 1.55–3.05 s queuing Lens Blur and
  1.23–1.98 s queuing Glow. These runs overlapped a software-rendering job.
- Tone statistics logging reads 32 bytes back to the CPU synchronously after
  the analysis. The recorded time to *queue* the tone prepass ends before
  that GPU wait. First-tile time includes it. The diagnostic remains useful
  for investigating black exports.
- One existing golden, `scene/lens-blur-depth`, exceeds tolerance on Mesa
  lavapipe 26.3.1 by the same amount before and after P3 (worst block mean
  2.6 levels on an 8-bit scale, tolerance 2). The two rendered PNGs have the
  same SHA-256, `b07988e70202106cb0ff8e5f0829a1ea9b1192f9d039e8ff50f49440a3557d1b`.
  The golden was kept. This isolates that failure from the dispatch change.

## Plan

Items are ordered by measured gain per effort. "Bit-identical" means the
export or preview bytes must not change: verify with render parity without
blessing, and with byte comparisons of CLI exports as above. Items marked
**decision** change preview density or output and need your approval first.

### P1. Set programs for several creative effects outside Adreno

- **Change:** Gate `has_several_creative_slot_effects` on the Adreno adapter
  (vendor `0x5143`), where it was measured. Everywhere else, compile the set's
  program.
- **Measured gain on this machine:** 10.9 s less cold compile per affected
  export variant (by the same ratio, about 15 s for the preview's). `apply_creative_effects` is
  2.0 s faster per export. Opening `UWU05122` after an update drops by roughly
  15 s.
- **Output:** bit-identical. Verified for `UWU05122`.
- **Check:** render parity, a CLI byte comparison for a Fog + Relight edit, and
  a cold compile on Mali before widening the gate. The Adreno measurement says
  nothing about Mali.

### P2. No compilation on the UI thread or in series

1. **Compile in parallel.** Compile a graph's missing programs on a small
   bounded pool before the first dispatch. Vulkan pipeline creation is
   thread-safe. The open's serial 0.34 + 1.79 + 5.92 s would become about
   5.9 s. The export compile-ahead (11.46 s on one thread) would become about
   6.5 s. Keep the `compile_probe` `serial` switch for crash isolation.
2. **Start with the decode.** Begin compiling the sidecar's programs when an
   open starts, beside the decode (about 2.5 s of CPU on `UWU05122`).
3. **Compile the export variant earlier.** Run the export compile-ahead
   ([export.rs:534](../../crates/calibraw-ui/src/app/processing_export/export.rs))
   at idle after an open, not when the Export tab opens. The session's export
   waited 6.5 s for it.
4. **Keep the canvas on newly enabled passes.** A newly enabled pass (local
   tone, capture sharpening, Glow) compiles on a worker while the canvas keeps
   its last frame. Today `effect_program` falls back to `Readiness::Wait` and
   lazy `ComputeProgram` compiles run on whichever thread encodes, here the UI
   thread for 1.35 s.
5. **Warm up after an update.** When the program cache misses after a version
   change, compile the common programs in both work formats at idle, at low
   priority. These are scene prepare, tone, local tone, view, and the Lens Blur
   and Glow sets.

- **Output:** none. Only the timing of compilation moves.
- **Check:** watch the log's thread names (no compile on `main`). Time a cold
  open and the first export with `MESA_SHADER_CACHE_DISABLE=true`. A
  cancellation or concurrency bug found here may get a Rust test (AGENTS.md).

### P3. Lens Blur's final gather over the pixels that are read

- **Change:** Extend `DefocusRead::Pixels` from the Glow prepass to final export
  tiles. Cover the core, widened by the reach of what runs after Lens Blur: Blur
  stages, near Glow, and creative effects that sample neighbours. Fall back to
  the whole tile for any consumer whose reach is not known. This is the
  audit's open item; on this GPU it is the single largest export cost.
- **Estimated gain:** `DSC04166` final gather 11.2 s → about 4–5 s, composite
  2.0 → about 0.8 s. This scales with the area ratio and needs measuring.
- **Output:** bit-identical inside the core. Check tile seams, silhouettes and
  the four Lens Blur parity cases.

### P4. Keep the RAW-stage scene on integrated GPUs

- **Change:** Allow `RawStageStore` when the adapter shares system memory
  (`IntegratedGpu`/`Cpu`), not only under a working-set limit. It already
  declines when memory is short. For 33 MP at 16 B/px it needs about 527 MiB of
  RAM. Consider deciding from the measured RAW-stage time of the first tone
  tile, so dedicated GPUs keep today's behaviour.
- **Estimated gain:** 2.6–3 s per repeated pass. That is about 8 s for edits
  with both maps (three repeats) and about 3 s for plain edits.
- **Output:** bit-identical; phones already take this path.
- **Check:** peak RSS, and the "kept scene" clocks.

### P5. Masks rasterized off the export thread, once per tile

- **Change:** Rasterize the next tile's mask layers on a worker while the GPU
  renders the current tile. Where memory allows, keep each tile's rasterized
  layers from the Lens Blur map pass for the Glow and final passes; drop them
  otherwise.
- **Estimated gain:** most of the 2–5.7 s `mask upload`, which today leaves the
  GPU idle for about 60 ms per tile per pass.
- **Output:** bit-identical, because the same rasterizer is used.

### P6. Geometry tail without per-dispatch waits

- **Change:** Encode a band's accumulate and resolve dispatches without
  `wait_for_submission` after each one. Pace by outstanding GPU time like
  `WorkEncoder`, so band N+1 renders while band N is sharpened and encoded.
  Upload the next source chunk while the GPU works.
- **Estimated gain:** 6.1 s → about 2 s with lens correction (the
  1.8 s of sharpening and encoding stays). The rayon batch of 32 rows
  (`EXPORT_CPU_ROW_BATCH`) can then be timed on its own.
- **Output:** bit-identical.

### P7. Smaller repeated export work

- **Air light:** bake `bake_scene_air_light` once per export, or keep each
  tile's result across the three passes. About 1.1 s saved on `UWU05122`.
- **Tone guide:** split `tone_guide_prepare` into a histogram-only pass for the
  tone prepass and a guide-only pass for later passes (the audit's item).
  About 0.2–0.5 s per pass here.
- **Diagnostics:** give paced waits their own export clock bucket, so the
  `Export thread time` line ranks CPU work correctly.

### P8. Size previews and crops for shared-memory GPUs (decision)

1. **Plan with the budget.** Treat `IntegratedGpu`/`Cpu` adapters like
   constrained devices when sizing preview edges, zoom crops and effect
   resources. Today their only memory logic is a refusal at allocation time.
2. **Cap Max on integrated GPUs (decision).** Cap the pixel scale at 1.0
   instead of 1.5. On this laptop that is 2.25× fewer pixels in every preview
   pass and Lens Blur at 645 MiB instead of 1479 MiB. It changes preview
   sharpness on such laptops.
3. **Lens Blur fallback (decision).** When Final textures do not fit, render the
   preview with Draft levels (502 MiB at 3385 px) or a smaller graph instead of
   leaving the effect out. Also show the dialog once per photo, not on every
   render. Draft levels outside a drag is a new use of the Draft tier.
4. **Retry the zoom crop smaller.** A refused crop is retried at a smaller edge
   or with less margin instead of showing "Preview failed". Also release the
   superseded crop graph first (the [desktop freeze investigation](2026_12_01_DESKTOP_GPU_FREEZES.md)).

### P9. Interaction on a slow shared GPU

- **Fresh drag decision:** reset the reduced-preview decision when the graph,
  effect set or tier changes. Also engage the reduced preview when the last
  fitted render exceeded `ENGAGE_ABOVE_MS`, instead of trusting an older median.
- **Shorter UI-thread queue:** render fitted refinements of heavy edits on a
  paced worker, as constrained devices already do
  ([M11 report](../M11_PERFORMANCE.md)). Otherwise, cap the UI thread's queued
  GPU work at about two chunks on shared-memory adapters.
- **Prefetch later:** start the neighbour prefetch after the DPI preview is
  installed and the GPU is idle.

### P10. Program cache housekeeping

- **Smaller cache file:** key the cache file by app revision or a hash of the
  composed shader sources, or rebuild it when the version changes. This keeps
  it near the working set (about 3–6 MB) instead of 50 MB that is read at
  startup and rewritten after every compile batch. Time the load and save
  first; they were not measured here.
- **Old cache:** remove `~/.cache/auraw` as an app-data cleanup migration
  (AGENTS.md: two minor versions).
- **Cache everywhere:** pass the persistent cache to the bake, lights, Remove,
  geometry, clipping and histogram programs.

### P11. The cost of `apply_view_node` (measure first)

It is the slowest program on Intel apart from the all-effects creative
program: 4.2–6.5 s cold, compiled twice per release (16- and 32-bit work
formats). Bisect which blocks drive Mesa's compile time (HSL neighbourhood
sampling, Point Color, grading, B&W) with the compile probe and
`MESA_SHADER_CACHE_DISABLE=true`. Then decide between feature `#ifdef`s like
the creative effects, or splitting the program. Each set adds a variant, so
this follows P2.

### Decisions needed before building

| Item | Question |
| --- | --- |
| P8.2 | Cap Max at 100% of screen pixels on integrated GPUs? |
| P8.3 | Render Lens Blur at Draft levels in a settled preview when Final does not fit? |
| Audit 4.2 | Larger export tiles on computers? At core 1024 / halo 432 every pass covers 3.4× the core. Dehaze sums per tile, so output moves by under one 8-bit level. |

## Expected result on this laptop

These are estimates from the measured pass times above, to be replaced by
measurements as items land.

| Case | Now | After P1–P7 |
| --- | ---: | ---: |
| Open `UWU05122`, first after an update | 26.9 s | about 8–10 s |
| Export `DSC04166`, warm (CLI, no lens) | 39.3 s | about 20–24 s |
| Export `UWU05122`, warm programs | about 38 s | about 22–26 s |
| UI-thread compile stalls | up to 1.35 s | none |

## Implemented

### P1

`EffectSet::has_several_creative_slot_effects` sends a set to the program with
every effect only on Adreno: Qualcomm's PCI vendor `0x5143` (Vulkan), `QCOM`
`0x4D4F4351` (Direct3D 12 on Windows on Arm), or an adapter name containing
"Adreno" (`several_creative_effects_render_generic`, effect_programs.rs), and
on every Android and iOS GPU, whose other drivers (Mali among them) were not
measured.

### P2

1. **Parallel compile.** A pipeline's construction first encodes its stages into
   a collecting `WorkEncoder`, which notes the program each pass would use, then
   compiles the missing ones on its own thread and up to two
   `calibraw-program-compile-N` threads (half the cores, at most three in all;
   one under the `serial` probe, on Android and iOS, and on Direct3D 12 and GL).
   wgpu-hal shares one DXC compiler among threads, which DXC does not support,
   so `compile_compute_pipeline` also serializes every compile on Direct3D 12
   and GL (`backend_compiles_concurrently`). The existing discarded warm-up
   encode then finds them compiled (`gpu/program_compile.rs`).
2. **With the decode.** The open starts `calibraw-open-program-compile` once the
   sidecar's edit is resolved, which is after the decode: the programs of the
   RAW stage depend on the proxy's layout and the sensor's, which only the
   decoded photo gives. It builds a proxy as the open does and compiles from a
   64 px tile of it into the template the open reuses, beside Lensfun, the
   highlight analysis and the proxy (about 1.2 s of CPU on `UWU05122`). Not on
   constrained devices, where its second proxy and graph would compete with the
   open's for memory.
3. **Export programs at idle.** `program_warmup.rs` replaces the Export tab's
   compile-ahead: once the photo and edit revision have been still for a second
   with nothing else pending; on constrained devices only while the Export tab
   is open, as before. Its tile now has the smallest export halo, not the
   edit's (up to 1208 px), which only sized the graph.
4. **No compile on the UI thread.** Except on constrained devices, the warm-up
   then compiles every program of the preview template (`TemplatePrograms::Every`:
   every pass's program and demosaic variant, the programs for no effects; not
   the programs with every effect). Until it has, and for an effect set whose
   program is new, a fitted render goes to the `calibraw-fitted` worker that
   constrained devices use, and the canvas shows a copy of the last frame
   (`RawGpuProgramTemplate::renders_without_compiling`). The zoomed crop and the
   reduced drag preview still render on the UI thread; they share the preview
   template, so they compile nothing once the warm-up is done.
5. **After an update.** The warm-up then compiles `TemplatePrograms::Common` of
   every shared template, preview and export (scene prepare, scene tone, local
   tone, view, the Lens Blur and Glow passes, and the Lens Blur and Glow set
   programs), and records the version in `gpu-common-programs-version` beside
   the pipeline cache. "Low priority" is one program at a time on one thread at
   idle, stopped between programs by another open; the OS thread priority is
   unchanged.

### P3

Final export tiles gather and composite Lens Blur over the part of the core
read back, expanded by the view transform's neighbourhood, the widest active
creative or Glow reach, and the progressive Blur stages. Glow's far map is
already built. Its near pyramid reads the same post-Blur image as the creative
slots. Other Lens Blur passes still cover their input textures.

Measured on Linux with Mesa lavapipe 26.3.1, release build, GPU stage timing
enabled. The discrete GPU had insufficient free memory for the baseline, so
these numbers are for software Vulkan. Both binaries exported
`UWU05122.ARW` with its saved sidecar, lens correction and
`--crop 1300,1400,1312,736`. That gives two tiles, a partial right tile, and a
1212 × 684 PNG after geometry. After warming both binaries, the runs in
reverse order gave:

| Time | Before | After |
| --- | ---: | ---: |
| Final-tile Lens Blur gather | 14.12 s | 3.09 s |
| Final-tile Lens Blur composite | 1.12 s | 0.30 s |
| All final-tile stages | 26.46 s | 11.06 s |
| Export worker | 55.84 s | 36.98 s |

All four PNGs were byte-identical (SHA-256
`e100691b32cb2212324b077518b6936d9907260ab79c6e77deb41103326691f7`).
Other builds were running on this host. Physical-device speedups and
full-photo timings for this change still need measurement.

### P9 (partial)

- Fitted renders of tier-dependent effects and light bakes use the existing
  paced worker on integrated and software adapters. This covers edits, DPI
  rebuilds and switching the original view. The normal Draft and Final
  parameters still determine the image.
- A slow completed batch can engage the reduced drag preview immediately when
  the fallback is enabled. Replacing the fitted graph clears the old timings.
  Worker timings end when the GPU finishes. UI batch timings include time
  spent submitting the work. Resetting samples for every effect-set or tier
  change on the same graph remains open.
- Neighbour prefetch waits for the fitted proxy, pending preview work and the
  dispatch gate after an interactive open. Shader warm-up starts its one-second
  idle interval again while an edit or export is busy, avoiding immediate
  repaint requests from an expired timer.

## Not measured

- Preview render times. They come only from the session log; there is no
  headless preview harness.
- Windows, macOS and Android.
- Pipeline-cache load and save time.
- What inside `apply_view_node` drives its compile time.
- The in-app geometry tail with this checkout, which needs a Lensfun build.

The X-Trans, AI and library items of the earlier audit remain open and were not
re-measured here.
