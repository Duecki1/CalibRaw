# Pixel 7 Pro tiled export performance

An original-size JPEG export of a 32.95 MP RAW with a tone and Glow edit took a median **28.3 s** on a Pixel 7 Pro. After the changes below it takes a median **20.0 s**, 29% less. Every export before and after produced the same file, SHA-256 `819c82417188ec59398430ee14f3b45e6778a38ef1af80811083b722e8bae0b3`.

None of the changes alters the render. Each one moves CPU work off the export thread's critical path, or spreads it across cores, so that it overlaps GPU work. The GPU's own work in the tone prepass is now the largest single cost. CPU mask rasterization is the largest one still on the export thread.

| Same saved edit, original-size JPEG, 120 Hz display | Before (5 runs) | After (3 runs) |
| --- | ---: | ---: |
| Whole-photo tone analysis | 10.52 s | 8.08 s |
| Glow map | 3.36 s | 2.80 s |
| Worker start → first final tile | 14.18 s | 11.14 s |
| Geometry, final sharpening and colour encoding | 6.54 s | 3.23 s |
| JPEG compression | 0.47 s | 0.48 s |
| Whole export worker | **28.28 s** (27.81–28.84) | **20.01 s** (19.94–20.12) |

Medians of individual runs. The first-tile and worker rows are cumulative. "After" is the final build. The four runs of the same code during the step-by-step measurement below took 20.23–20.39 s.

## Setup

- **Device:** Pixel 7 Pro (Google Tensor G2 `GS201`, Mali-G710), Android 17, display at its default 120 Hz.
- **App:** CalibRaw Profiling 1.5.1 (`de.duecki.calibraw.profiling`), built with `./gradlew assembleProfiling`.
  - "Before" is commit `11bb3a4b`.
  - "After" is that commit plus the changes below.
- **Photo:** the 7028 × 4688 Sony Bayer file `DSC04166 (1).ARW`, exported in portrait orientation (4688 × 7028), with lens correction.
- **Edit:** tone adjustments, a Glow whose spread reaches past the tile halo, and two adjustment masks:
  - a linear gradient plus a 191-dab brush stroke;
  - a second linear gradient.
- **Export settings:** JPEG, quality 90, original size, sRGB, exported from the Export panel in Develop.
- **Tile plan:** 70 tiles, each with a 768 px core and a 288 px halo.
- **RAW-stage scene staging:** the scene (610.8 MiB) exceeds 1/8 of available memory, so it is staged to a file beside the output, as on the Lenovo Tab M11 ([M11_TILED_EXPORT.md](M11_TILED_EXPORT.md)).

**Timings** come from the worker's diagnostics in logcat (`CalibRaw:I`), including the export thread's own clock ("Export thread time in seconds").

**CPU profiles** were recorded as follows:
- **Command:** `simpleperf record --app de.duecki.calibraw.profiling -e cpu-clock -g -f 1000`, started right after tapping Export, because simpleperf does not follow threads created before it starts.
- **Symbols:** symbolized from the unstripped `target/aarch64-linux-android/release` library through the NDK's `binary_cache_builder.py`.

## Where the time went

1. **The tone prepass waited on the staged scene's writes.**
   - **Measurement:** `pwrite` was 25% of the export thread's profile, about 2.4 s.
   - **Cause:** the readback callback wrote each scene row to the staging file on the export thread. The tone prepass paces its GPU submissions, waiting whenever about 0.1 s of work is outstanding. So while the export thread wrote, the GPU had nothing new queued. [Pacing](../crates/calibraw-gpu/src/pipeline/gpu/work.rs)
2. **One core reads GPU-mapped memory slowly.**
   - **Measurement:** converting each final tile's readback (`read_rgb`) took 2.2 s for about 660 MB. Copying the scene readback into a buffer took 1.4 s for a similar amount.
   - **Rate:** both are 300–450 MB/s, far below a memory copy. The mapped readback memory behaves as uncached.
   - **Spread:** the geometry resampler's band readback goes through the same kind of mapping.
3. **Mask rasterization ran on the export thread.**
   - **Measurement:** across the Glow map prepass and the final tiles it took 5.3 s ("mask upload"), most of the 3.4 s Glow prepass.
   - **Hottest code:** the lens-corrected mask coordinates (`CorrectedPositions::position`) were the hottest symbol in the whole profile, at 10.4% of all samples. Brush dab coverage (`StrokeGroupCoverage::accumulate`) was next, at 6.5%.
   - **Repetition:** each tile's masks are rasterized once per pass, so twice for this edit.
4. **Finalizing ran the GPU and the CPU one after the other.**
   - **GPU side:** the geometry resampler waits for each region dispatch.
   - **CPU side:** the rows it hands over were sharpened and colour-encoded on rayon, in batches of 32, before the next band was resampled. The 6.5 s were about 3 s of each.
   - **Encode cost:** colour encoding (`display_linear_rec2020_to_srgb`, with its `cbrtf`, `powf`, `expf` and `log2f`) and output sharpening each took about 10% of all CPU samples.
5. **The UI took a large share of the CPU.**
   - **Profile share:** the UI thread took 15% of all samples during the export.
   - **What it does:** at 120 Hz it repaints the Develop view and Export panel every frame while the progress bar animates. The Moduwu progress bar (`moduwu-design/src/progress.rs`) requests a repaint every frame.
   - **Experiment:** with the display limited to 60 Hz, the same export took 27.07–27.19 s against 27.81–28.84 s at 120 Hz, about 1.1 s less.
6. **A backgrounded export is about 3× slower.**
   - **Measurement:** with the app sent to the background mid-export, the export took **77.2 s**:
     - the tone prepass took 42.3 s;
     - the Glow map took 20.5 s;
     - the kept-scene readback alone took 31.9 s.
   - **Cause:** Android deprioritizes the threads of a background app.

## Changes

Each change was measured on its own, in this order. The medians are of the warm runs; the first run after an install also compiles programs.

| Change | Whole export | Where it shows |
| --- | ---: | --- |
| Before | 28.28 s | |
| Scene writer thread and separable lens coordinates | 25.6–26.3 s | Tone prepass 10.5 → 9.0–9.2 s |
| Parallel RGBA32 readback | 24.94 s | Tile readback 2.2 → 0.9 s |
| Parallel scene and band readback copies | 23.79 s | Kept-scene readback 1.4 → 0.7 s; tone prepass 7.8–8.6 s |
| Row encoder thread | 20.93 s | Finalizing 6.5 → 3.2 s |
| Mask rasterization one tile ahead | **20.27 s** | Glow map 2.94–3.02 → 2.75–2.81 s |

- **Scene writer thread.** [raw_stage_store.rs](../crates/calibraw-gpu/src/pipeline/export/raw_stage_store.rs)
  - **What changed:** a staged canvas now copies each tile's rows from the readback and hands them to a `calibraw-export-scene-write` thread. The thread writes them while the export thread queues the next tile.
  - **Memory:** the hand-over waits while the previous tile is still being written, so at most two tiles' rows (about 19 MB at this tile size) are held. The buffers are reused.
  - **Before the first read:** the tone prepass waits for every write (`finish_writes`), and a failed write still drops the store. The writes took 1.3–1.5 s on their own thread.
- **Separable lens coordinates.** [lens_map.rs](../crates/calibraw-core/src/pipeline/geometry/lens_map.rs), [raster.rs](../crates/calibraw-core/src/pipeline/masks/raster.rs)
  - **Insight:** a pixel's place on the corrected-position grid depends on its column for x and its row for y.
  - **What changed:** `corrected_region_uv` now places each column and row once (`CorrectedPositions::column`, `row`). Per pixel it only interpolates (`at`).
  - **Exactness:** the floating-point operations and their order are unchanged.
- **Parallel readback copies.** [readback.rs](../crates/calibraw-gpu/src/pipeline/gpu/readback.rs), [geometry_resample.rs](../crates/calibraw-gpu/src/pipeline/gpu/geometry_resample.rs)
  - **What changed:** three copies out of GPU-mapped memory now run on every core: the final tiles' RGBA32 readback, the scene readback (`SceneRows::copy_into`) and the resampler's bands.
  - **Exactness:** the same bytes land in the same places.
- **Row encoder thread.** [geometry_output.rs](../crates/calibraw-gpu/src/pipeline/export/geometry_output.rs)
  - **What changed:** a `calibraw-export-encode` thread sharpens, encodes and writes the resampled rows, in order. Meanwhile the export thread resamples the next bands on the GPU.
  - **Memory:** up to 128 rows (two bands, about 7 MB) wait between them.
  - **Progress and errors:** the Finalizing progress now counts encoded rows. A cancellation or resample failure stops the encoder after the rows it was sent. An encoder failure is reported in place of the resampler's send failure.
  - **Diagnostics:** the log line gives the encoder's own time.
- **Mask rasterization one tile ahead.** [mask_ahead.rs](../crates/calibraw-gpu/src/pipeline/export/mask_ahead.rs)
  - **What changed:** in the Lens Blur and Glow map prepasses and the final tiles, a `calibraw-export-mask-raster` thread rasterizes the next tile's mask layers. Meanwhile the export thread renders and reads back the current one.
  - **Worker lifetime:** the thread lives for the export, so the thread-local coverage buffers are reused.
  - **Fallback:** a layer that was not rasterized ahead for the same region and extent is rasterized as before.
  - **Remaining wait:** the export thread still waits 2.6 s for it ("mask rasterization wait"). Rasterization is still the longest part of each tile in these passes.

The export thread's clock now times "mask rasterization wait", "mask rasterization" and "mask upload" separately, and "kept scene write wait". The finalizing line gives the encoder's time.

### Tried and reverted

Raising the sharpen-and-encode batch from 32 to 128 rows (`EXPORT_CPU_ROW_BATCH`) did make the encoder faster: 2.6 s instead of 2.9–3.0 s. But finalizing took longer, 3.7–3.8 s, and so did whole exports, 20.7–21.8 s. The batch stays at 32.

## Not changed

These need a decision or work outside this change:

- **The Moduwu progress bar's repaints.**
  - **Behaviour:** an animated progress bar requests a repaint every frame. During a 20 s export, 120 Hz costs about 1.1 s against 60 Hz.
  - **Proposal:** capping the animation's repaint rate (for example `request_repaint_after` at 30 Hz) would give most of that back.
  - **Why not here:** Moduwu is a separate repository.
- **Background exports.**
  - **Behaviour:** a backgrounded export is about 3× slower.
  - **Proposal:** running exports from an Android foreground service (with its notification) would keep the threads' priority.
  - **Why not here:** this is a platform and UX change of its own.
- **Mapped readback memory.**
  - **Observation:** the copies out of mapped readback buffers are now spread across cores, but reading that memory is still slow.
  - **Unverified cause:** I have not checked which Vulkan memory type wgpu picks for `MAP_READ` buffers on Mali, or whether a host-cached type exists there.
- **The scene staging threshold.**
  - **Behaviour:** the store went to a file with about 2.6 GB of memory available, because 610.8 MiB exceeds the 1/8 share.
  - **Proposal:** a memory store would avoid the writes and the scene-read thread.
  - **Constraint:** the share was chosen after an out-of-memory failure on another phone. Changing it needs measurements on low-memory devices.
- **Brush dab coverage.**
  - **Behaviour:** each dab evaluates every pixel of its bounding box.
  - **Option:** limiting each row to the dab's chord, widened by a pixel and then confirmed with the exact test, would skip the box's corners and keep the output identical.
  - **Expected gain:** about a fifth of that loop.
- **The GPU's own work.**
  - **Size:** the tone prepass's RAW and tone passes (about 6.7 s of the export thread's clock, mostly paced waits) are now the largest cost.
  - **Further measurement:** GPU timestamps, as in the M11 investigation, would split them.

## Verification

- **Output:** every export in this investigation, before and after each change, produced a JPEG with SHA-256 `819c8241…e8bae0b3`.
- **Checks:** the workspace checks pass:
  - `cargo fmt --check`;
  - clippy with the project's flags;
  - `cargo test --workspace --all-targets`, including the render parity cases;
  - `cargo xtask arch-check`, `cargo xtask migrations` and `cargo xtask ui-lint`;
  - `cargo deny check`.
- **Saved logs:** the logcat runs are kept in `~/calibraw-baselines/2026-12-05-pixel7pro-tiled-export/` on the development machine.
