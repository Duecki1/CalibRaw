# Export speed: measurements and plan

A same-size JPEG export of a 33 MP RAW takes **21–24 s on a Pixel 7 Pro** whether or not the edit uses Glow. The [Lenovo Tab M11 report](M11_TILED_EXPORT.md) recorded **131–171 s** on that tablet. This report re-measures the Pixel from scratch and plans every change found. Exact changes that were prototyped together brought the Pixel to **11.3 s** for the default edit and **16.9 s** for the Glow edit, with byte-identical JPEGs.

**Memory decision:** for now no change may raise memory use, because of the risk of out-of-memory crashes. Larger tiles and a larger memory share for the scene are therefore deferred. Each item below states its memory effect. Without them, the measured exact changes bring the default edit to **14.0 s** (−38%).

This builds on the [Pixel 7 Pro report](PIXEL7PRO_EXPORT_PERFORMANCE.md), whose changes are in the code: scene writer thread, parallel readback copies, the geometry row encoder thread and mask rasterization one tile ahead. It also builds on the M11 report's remaining plan, which items 7–10 below absorb.

## Status

Items 1–4, 13 (in part) and 16 are implemented. Every JPEG of the default, full, Glow-without-lens and Highlights/Shadows edits stayed byte-identical on the Pixel and the desktop, and render parity passes at normal and forced-short chunks.

| Pixel 7 Pro, export worker time | Before | After |
| --- | ---: | ---: |
| Default edit, CLI, median of 3 | 21.4 s | **12.0 s** |
| Highlights/Shadows only, CLI, 1 run | 15.2 s | 12.7 s |
| Full edit, in-app, median of 3 | 19.1 s | 20.1 s (within run-to-run spread) |

- **Full edit:** none of these items reach it. It takes the geometry path and reads the tone guide, and its Glow map keeps the default tiles (below). Only the JPEG change applies, and it is hidden by GPU time.
- **Item 3 exception:** square covering cores are not applied to an edit with a Lens Blur or Glow map. Each map cell's sum is split across the tile cores that share the cell, so moving tile edges changed 871 pixels by one 8-bit level in a Glow edit. Such edits keep the default tiles unless that rounding is accepted.
- **Item 16:** during an in-app export, the app presented about 23 frames a second on the 120 Hz display.
- **Desktop:** the default edit went from 1.89 s to 1.30 s, the full edit from 3.16 s to 2.63 s.

Item 13 is implemented for 8- and 16-bit sRGB exports with geometry. Other output spaces, float masters and exports without geometry still finish on the CPU: without geometry the encode thread already overlaps the GPU, and moving it would add a GPU round trip to every band. Render parity passes without a re-bless: 126 of 128 renders are identical, and two differ by one 16-bit level. A scratch export matrix with crop and rotation gave identical float and Display P3 files, three 8-bit samples off by one, and about 0.2% of 16-bit samples off by at most 8/65535.

| Full edit, CLI, interleaved | Before | After |
| --- | ---: | ---: |
| Pixel 7 Pro, geometry tail, 3 runs | 3.30–3.33 s | 2.41–3.02 s |
| Pixel 7 Pro, export worker, 3 runs | 21.1–25.1 s | 21.8–25.4 s (develop-stage noise) |
| Desktop, JPEG | 2.48 s | 2.22 s |
| Desktop, 8-bit TIFF | 2.38 s | 1.78 s |

- **Pixel tail:** it is now held by JPEG compression (1.4–1.8 s beside the rows, against 0.8 s before), which runs slower while the CPU idles more. Reading the mapped rows on one thread took a third of the time rayon took.
- **Low-end GPUs:** the finishing dispatches keep `driver_workgroup_limit` and are awaited one at a time. Only the band's last one shares a submission with its readback copies. This was not run on the Samsung, Xiaomi or Redmi devices whose crashes those limits fixed.

## How it was measured

- **Device:** Pixel 7 Pro (Mali-G710, Vulkan) over adb, running `calibraw-develop-export` built for arm64 at `611e45ae`.
- **Photo:** `DSC04166.ARW`, 4688 × 7028 Bayer.
- **Edits:**
  - **Default:** no sidecar, so the adaptive defaults: deconvolution capture sharpening, colour denoise and no tone consumer.
  - **Full:** Highlights/Shadows, two masks, Glow and lens correction.
- **Runs:** warm, JPEG quality 90.
- **Exactness:** every variant below wrote the same JPEG (MD5 `98b8078a…` default, `df86814d…` full) unless marked otherwise.
- **Experiment build:** environment-gated knobs that were never committed. They:
  - time each pass alone, waiting after it, because Mali's GPU timestamps return impossible values;
  - set the tile core and drop part of the halo;
  - change the pacing;
  - keep the scene in memory;
  - move the row sink to its own thread.
- **Cross-check:** in-app exports of the full edit took 20.4–20.6 s, against 22.1–24.3 s for the CLI. The CLI also spends 0.75 s compiling shader modules, which the app prewarms. The app's tile plan was the same: 70 tiles, core 768, halo 288.
- **Desktop:** RTX 4070 Ti, 1.8–2.9 s per export.

## Where the time goes

### Pixel 7 Pro, default edit, each pass timed alone

| Pass | Time | Share |
| --- | ---: | ---: |
| Capture deconvolution (divide 4.1 s, multiply 3.7 s, prepare 1.1 s) | 10.3 s | 43% |
| Colour denoise | 6.6 s | 27% |
| Demosaic (finish 2.8 s, RCD 2.3 s) | 5.0 s | 21% |
| Output passes | 1.4 s | 6% |
| Highlight reconstruction | 0.5 s | 2% |

### Pixel 7 Pro, full edit, each pass timed alone

- **Tone prepass:** 11.9 s, almost all of it the RAW stage.
- **Glow prepass:** 2.8 s. Scene tone took 1.4 s, the tone guide 0.7 s and scene preparation 0.4 s; the final tiles compute all three again.
- **Final tiles:** 5.7 s. Creative effects took 1.5 s, view transform 1.3 s, scene tone 1.0 s, tone guide 0.9 s and the Glow near pyramid 0.6 s.

### Causes, each measured

1. **Every pass runs over the whole padded tile.** At core 768 and halo 240, 70 tiles dispatch 70 × 1248² = 109 M pixel positions for a 33 M pixel photo, 3.3× overdraw.
   - The halo accounts for part of it.
   - The rest is overhang: square tiles overhang the photo, and the last column's core is 80 px wide, the last row's 116 px.
   - **GPU time follows dispatched area:** 0.55× the area took 0.51× the time.
2. **The tiles are small because the mobile memory budget is small.**
   - The budget is min(working-set share, MemAvailable / 16). Android reported 2.3–3.3 GB available on a 12 GB phone with full zram, so the budget came to 168–208 MiB and the core stayed at 768.
   - **Measurement:** core 1760 (12 tiles, 488–616 MiB resident) cut the default export from 21.9 s to **12.5 s**.
3. **The halo reserves the tone guide's 64 px when nothing reads the guide.** A normal export skips the guide when `needs_export_tone_prepass()` is false ([gpu.rs](../crates/calibraw-gpu/src/pipeline/gpu.rs), `dispatch_export_region_from_scene`), but [`required_export_tile_halo`](../crates/calibraw-core/src/pipeline/processing/tiles.rs) always adds `TONE_GUIDE_SUPPORT`. Dropping it gave a 21.6 s → **18.6 s** default export.
4. **Without geometry, output rows block the GPU.**
   - **Cause:** the non-geometry path sharpens and encodes each band's rows on the export thread before it queues more tiles. The "output rows" timer spent 5.0–5.6 s waiting there.
   - **Measurement:** handing rows to their own thread cut the export from 22.6 s to **16.9 s**.
   - **Desktop:** the same serial step takes 0.63 s of a 1.8–2.9 s export.
5. **Final sharpening and colour encoding cost about 25 CPU-seconds per export.**
   - **Cost:** a pinned benchmark of the sharpen gives 100 ns/px on a big core and 520 ns/px on a little core. Encoding costs about the same.
   - **Geometry path:** this work runs after the GPU has finished, a 3.1–3.4 s tail.
   - **Tablet:** the M11 report measured that tail at 12.5–16.0 s.
6. **Readback memory is uncached on Mali.**
   - **What the device offers:** the Mali-G710 has no memory type that is both coherent and cached. Type 0 is `DEVICE_LOCAL | HOST_VISIBLE | HOST_COHERENT`; type 1 is `DEVICE_LOCAL | HOST_VISIBLE | HOST_CACHED`.
   - **What wgpu picks:** gpu-allocator 0.28 asks for coherent and cached memory for `GpuToCpu` and falls back to coherent, so wgpu places every `MAP_READ` buffer in type 0.
   - **Measured read speed:**
     - Type 0: **1.5 GB/s** on a big core and **108 MB/s** on a little core.
     - Type 1, including the invalidate: **11.5 GB/s** and **3.3 GB/s**.
     - An ordinary heap copy: 14.7 GB/s and 4.2 GB/s.
   - **wgpu side:** wgpu-core already invalidates non-coherent read mappings (`device/mod.rs`), so only the allocator's choice is missing.
   - **Prior art:** Dawn made the same change ([Dawn commit](https://dawn.googlesource.com/dawn/+/78bcfab96d81f28fd6a0a1be7aee7c2401b22ce6), [selection rule](https://dawn.googlesource.com/dawn/+/9729a6380ccabcd595d415afbe83427072091dd7)).
7. **Larger tiles need the scene in memory.**
   - **Measurement:** at core 1760 with the scene staged to a file, the full edit took 22.1 s. The kept-scene upload took 5.0 s because reading one tile ahead could not keep up. With the scene in memory it took **17.3 s**.
   - **Alpha:** only `scene_source.wgsl` reads the scene texture, and only `.xyz`, so the store could keep RGB.
8. **Pacing drains the GPU.**
   - **Cause:** a paced export thread waits for its latest submission whenever 100 ms of work is outstanding.
   - **Measurement at core 768:** with pacing off the default export took 18.8 s against 21.0–22.4 s. Waiting for the previous submission instead took 20.7 s.
   - **Measurement at core 1760:** the previous-submission wait saved 0.4 s.
9. **Masks are rasterized per tile and per traversal.** At core 768 the export thread waited 2.5–3.3 s for rasterization; at core 1760 it waited 0.2–0.5 s.
10. **Smaller items:**
    - The padded RAW tile is extracted even when the scene is kept: 0.7–0.9 s.
    - JPEG compression starts only once the whole raster exists: 0.47–0.52 s on the Pixel, 0.43 s on the desktop.

### Changes tried together

| Pixel 7 Pro | Default edit | Full edit |
| --- | ---: | ---: |
| Baseline | 21.0–22.6 s | 22.1–24.3 s |
| Row thread, no tone-guide halo (no more memory) | **14.0 s** | — |
| Core 1760, scene in memory (more memory: deferred) | 12.5 s | 17.3 s |
| Row thread, no tone-guide halo, core 1760 (deferred) | 11.3 s | — |
| Same, plus waiting for the previous submission (deferred) | 10.8 s | 16.9 s |

- The row thread and the halo do not apply to the full edit: it takes the geometry path and reads the tone guide.
- The exact sharpen rewrite (computing each row's luminance and `log2` once) gave the same JPEG. It took 20% off the sharpen on a big core and 8% on a little core, because `exp` and `powf` dominate.

## Plan

**Order:**

- Items 1–6 are small, exact and independent.
- Items 7–8 change the memory policy. They are deferred by the memory decision.
- Items 9–12 cut GPU work. With tiles staying at 768 px, item 9 is the largest remaining gain on phones, and mask rasterization (item 12) keeps its 2.5–3.3 s wait.
- Item 13 changes output numerics and is a separate decision.

**Memory:** every item that is not deferred lowers memory use or leaves it unchanged. The one exception is item 2. It holds one extra band, which it takes from the export's existing intermediate allowance, so no limit is raised.

**Exactness:** each item is *exact* (the JPEG stays byte-identical) unless it says otherwise.

### Small exact changes

1. **Leave the tone guide's support out of an export halo that has no tone consumer.**
   - **Gain:** −3.0 s (−14%) on the default edit, measured.
   - **Where the decision lives:** whether the guide runs is `GpuParams::needs_export_tone_prepass`, so the worker passes it to the halo calculation. Haze is already covered: Dehaze makes the predicate true.
   - **Memory:** less. The padded tile shrinks from 1248² to 1120², and the measured GPU resident set from 178.8 to 146.5 MiB. Today's 768 px tile already exceeds the computed budget, which is used only to grow tiles. So a smaller halo never grows the tile.
   - **Who keeps the full halo:**
     - The preview's detail tiles (`preview_detail_halo` in calibraw-ui), because the preview renders the guide.
     - The crop renders in `export/crop.rs`.
2. **Sharpen and encode rows on their own thread without geometry.**
   - **Gain:** −5.6 s (−25%) on the default edit, measured. Desktop gains the serial 0.6 s.
   - **Reuse:** move `geometry_output.rs`'s encoder thread into one shared helper. This removes duplication: the second caller is the non-geometry path.
   - **Hand-over:**
     - Rows arrive a band at a time, so pass whole bands rather than copying rows.
     - A queue of one band lets the next band render while this one is encoded.
   - **Memory:** one extra band, about 43 MB at core 768.
     - Reserve it from the export's existing intermediate allowance (`IntermediateMemory`). If the reservation fails, keep today's serial hand-off.
     - For JPEG, item 4 frees more than this.
3. **Size square cores to cover the photo at every tile size.**
   - **Gain:** about −10% of dispatched area at the default size, estimated: 70 × 1184² instead of 70 × 1248².
   - **What changes:** `device_export_core_edge` already balances cores, but only when the fitted size exceeds the default.
   - **Memory:** less. The padded tile shrinks from 1248² to 1184².
   - **Later option:** cores that differ per axis would save about 14% but touch `TileSpec`. After item 9 the overhang is no longer dispatched, so square covering is enough.
4. **Compress the JPEG while the rows arrive.**
   - **Gain:** −0.45 s on the Pixel, −0.43 s on the desktop.
   - **How:** jpeg-encoder 0.7.1 in interleaved 1:1 mode pulls rows in order through `ImageBuffer::fill_buffers`, so the encoder can run on its own thread fed by rows. The bytes are the same.
   - **Memory:** less. The whole RGB8 picture is no longer held (94.3 MiB for this photo; `render_slide_rasters` in `encoders.rs`). Where the allowance is short, its staging file is no longer written and read either.
   - **Carousel:** each slide needs its own encoder fed at the same time, so a carousel may keep the raster at first.
5. **Skip padded-tile extraction when the kept scene is loaded.**
   - **Gain:** 0.7–0.9 s on mobile.
   - **Memory:** unchanged or less.
   - **Check first:** tile-local CFA phase, highlight parameters and reflected edges come from the extraction today (M11 report).
6. **Pace on the previous submission.**
   - **Gain:** 0.3–1.7 s at core 768 and 0.4 s at core 1760, measured.
   - **Memory:** unchanged. A chunk is commands, not new textures.
   - **Trade-off:** a UI frame may then wait behind two chunks. To keep today's 100 ms worst case, halve `CHUNK_TARGET` when the depth is two.
   - **Accept only after:** measuring in-app frame times during an export.

### Memory policy (deferred)

Not now: both items raise memory use, which risks out-of-memory crashes. Revisit them after validation on low-RAM devices.

7. **Size mobile tiles from the device's RAM instead of MemAvailable / 16.**
   - **Gain:** −43% on the default edit and −22% on the full edit (with item 8), measured at core 1760.
   - **Why the current input is wrong:** Android reports low MemAvailable because cached apps and zram hold memory that the low-memory killer gives back.
   - **Candidates:**
     - Budget tiers by total RAM, with the current rule as the floor.
     - Measure the knee at cores 1024, 1280, 1536 and 1760.
   - **Constraint:** the 1/8 scene share was set after an out-of-memory failure on another phone. Validate on the M11 and on that phone before shipping.
   - **Side effect:** larger tiles also shrink the mask rasterization wait (cause 9) and the Glow prepass (2.8 s → 1.3 s).
8. **Keep the scene in memory whenever the tiles are large.**
   - **Memory share:** raise the memory share under the same validation as item 7.
   - **File fallback:** where the scene must go to a file, read more than one tile ahead. That holds more tiles in memory.
   - **Store RGB (can go ahead now):** alpha is never read, so this is exact and needs 25% fewer bytes, in memory and in the staging file.
     - Admission keeps today's rule (at most an eighth of available memory), so no export holds more than that rule allows today.
     - Some scenes that went to a file would then fit in memory under the same rule. If even that is unwanted, decide admission on the RGBA size.

### Less GPU work

9. **Dispatch each pass only over the pixels its consumers read.** This generalizes M11 items 2 and 4.
   - **Gain:** about −40% of dispatched area at core 768 and −23% at core 1760, estimated from geometry.
   - **Mechanism:**
     - `DispatchBand.origin` in `common.wgsl` reserves x, z and w, and only `y` is added today.
     - Extend it to a rectangle.
     - Compute each pass's rectangle backwards from the readback core, the stored scene, the histogram and the map consumers. Grow it by each later pass's support in `tiles.rs` and clip it to the image.
   - **Keep:** pass order, tile coordinates and pacing.
   - **Checks:**
     - render parity at normal and forced-short chunks;
     - crops, X-Trans, Remove and Lens Blur + Glow edits.
   - **Memory:** unchanged.
   - **Glow input:** bounding the Glow prepass's upstream passes is the same mechanism (M11 item 3), so it lands here rather than as a separate cache.
10. **Make capture deconvolution cheaper without changing its arithmetic.** It is the largest pass on both devices: 43% here, and 70 s of a 131 s export on the M11.
    - **Current cost:** each of the up to 69 taps of `capture_blur` loads a whole RGBA32F texel for one channel, and every pixel recomputes 5 `exp`.
    - **Prototype:**
      - Load the workgroup's block plus a 4 px apron of the one channel into workgroup memory.
      - Build the Gaussian table once per workgroup where sigma is uniform, keeping the per-pixel edge path.
    - **Exactness:** same weights and the same summation order, so exact on a given GPU. Follow the shader stability rules.
    - **Memory:** workgroup memory only.
11. **Colour denoise** (27% here, 33 s of 60 s on the M11). Re-measure after item 9 removes its overlap at tile borders, then profile its scales before changing kernels.
12. **Mask rasterization.**
    - Re-measure after item 7.
    - If it still matters, limit brush dabs to their chord: exact, about a fifth of that loop, as the Pixel report estimates.
    - Only then consider caching the layers between Glow and final (about 126 MiB for this photo).

### Changes output numerics: needs a decision and a re-bless

13. **Final sharpening and colour encoding on the GPU.** Implemented for sRGB with geometry (Status).
    - **What it removes:**
      - the 3.1–3.4 s geometry tail on the Pixel, about 20% of the optimized full export;
      - about 25 CPU-seconds per export;
      - 12.5–16 s on the M11.
    - **Readback:** it also reads back 3 bytes per pixel instead of 12.
    - **Memory:** less. The readback buffers shrink to a quarter.
    - **Reuse:** sRGB reuses `apply_output_encoding` in `profile.wgsl`, which the CPU path already mirrors. Other output spaces need `OutputTransform` on the GPU or stay on the CPU.
    - **Cost:** GPU and CPU `exp`, `log2` and `pow` differ by a few ULP, so 8-bit values change by one at some boundaries. The parity goldens must be re-blessed, and the change says so.
    - **If rejected:** do the exact CPU rewrite above instead, for 8–20% of the sharpen.

### Platform

14. **Readback in cached memory on Vulkan.**
    - **Gain:** 8× (big core) to 30× (little core) faster copies out of every readback, measured. Export-level gain still to measure: the readback timers (0.4–1.0 s for tiles, 1.5–2.2 s for the scene) include GPU waits.
    - **Fix:** gpu-allocator should prefer `HOST_VISIBLE | HOST_CACHED` for `GpuToCpu` when no coherent cached type exists. wgpu already invalidates such mappings.
    - **Memory:** unchanged. The buffers keep their size and move to a different memory type.
    - **Recommended route:** propose it upstream, and carry a `[patch.crates-io]` fork until it lands.
    - **Rejected alternative:** a raw Vulkan readback path through wgpu-hal would need its own host barriers and `unsafe`.
    - **Other drivers:** check which memory types Adreno and others report; on a driver with a coherent cached type, nothing changes.
15. **Export from an Android foreground service.** The Pixel report measured a backgrounded export 3× slower. Not re-measured here.
16. **Cap the progress bar's repaint rate in Moduwu.** The Pixel report measured 1.1 s at 120 Hz. Not re-measured here.
17. **Per-pass timing on Mali.** Stage timestamps are unusable there. The serialized per-pass timing used here could become a diagnostic option beside `CALIBRAW_GPU_STAGE_TIMING`.

## Not measured

- **Low-RAM devices:** this phone has 12 GB. Items 7 and 8 are deferred until they are validated on the M11 and on the phone that failed before.
- **Desktop integrated GPUs:** none was available. There, the RAW stage is computed again in every traversal. Keeping the scene, as phones do, may help.
- **Estimates rather than measurements:**
  - The gains of items 3 and 9 come from dispatched area.
  - Items 10 and 14 need prototypes.
- **Run-to-run spread:** the CLI numbers are single runs. Back-to-back runs of the same build differed by about 1 s. Accept each change on medians of three warm in-app runs, as the M11 report sets out.

## Acceptance for each change

- **Exactness:** exact items must keep both JPEG hashes above and pass render parity.
- **Items that change output:** item 13 re-blesses and says so.
- **Timing:** report in-app worker time and time to first tile, with the selected core and halo.
- **Memory:** on mobile, also report the minimum available RAM.
