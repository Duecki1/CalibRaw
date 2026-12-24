# Lenovo Tab M11 editor performance

## Device and method

The initial measurements used ADB on 2026-12-02 with a Lenovo TB330FU running Android 15, a Mali-G52 MC2 GPU and 3814 MiB RAM. The release-optimized profiling APK embedded revision `c00eeeb7`. The profiling app used a separate library with a copy of the benchmark RAW `DSC03335.ARW`. The High fitted preview was 474 × 710. GPU stage timestamps were enabled.

Four two-second swipes moved each adjustment back and forth. Preview updates below count completed GPU batches from the app's drag diagnostics. The GPU column measures the Output stage, excluding input handling and presentation. Lens Blur overwhelmed input processing and only two drags were logged. Bloom, Lens Blur and Relight used the repository's global-effect parity settings. The initial Lens Blur and Relight cases used the fixtures' 144 × 96 depth maps.

| Gesture | GPU Output | Preview updates/s |
| --- | ---: | ---: |
| Exposure | 26 ms median | 26 |
| Shadows | 28 ms median | 24–25 |
| Exposure with Bloom | 59 ms median | 13–14 |
| Exposure with one Relight light | 100 ms median | 8.6–8.7 |
| Exposure with depth Lens Blur | 2.04–2.08 s during interaction, 22.5–22.6 s for completed refinements | 0–0.5 |

## Findings

- Every drag reported that the GPU was slow, yet used zero reduced batches. The 1,280-pixel eligibility floor excludes this tablet's fitted photo at High. Lens Blur already has a Draft tier. Its gather still consumed roughly 1.7 seconds of a 2.04-second Output stage and 22.1 seconds of a 22.5-second refinement. Dispatch-band timings can overlap, so use the stage totals for comparisons.
- Bloom's exposure drag rebuilt the emitting-image pyramids and ran the creative composite. Exposure changes their source. For a Bloom Amount or Warmth edit, the emitting image depends on upstream colour, mask coverage and threshold, so caching those pyramids separately is worth investigating. The creative pass itself still has to run.
- In the editor a fresh depth mask took 151.41 s with both models already installed. Distill used 103.65 s including session creation, then MoGe used 46.74 s. The source was 427 × 640, upscaled to 1036 × 1540 for disparity and 700 × 1036 for geometry. Peak app RSS sampled every two seconds reached 1538 MiB. The Sky job finished in 7.67 s. In the original build the mask worker checked cancellation before entering inference. A cancellation during Distill could still start MoGe.

### Isolated model measurements

One run per configuration, using the profiling APK's ONNX Runtime library, CPU, two intra-op threads, arena and prepacking disabled. Peak RSS is for the isolated process. Editor source capture, mask refinement and any second Subject crop pass add cost. The first timing sweep used a rotated embedded JPEG.

| Model | Input | Session load | Inference | Peak RSS |
| --- | --- | ---: | ---: | ---: |
| SkySeg | 320 square | 1.3 s | 5.8 s | 409 MiB |
| SAM 2.1 Tiny encoder | 1024 square | 4.4 s | 16.7 s | 828 MiB |
| BiRefNet Low | 768 square | 8.3 s | 23.3 s | 878 MiB |
| BiRefNet Medium | 1024 square | 8.6 s | 41.8 s | 1316 MiB |
| Distill Small | 1036 × 1540 | 4.3 s | 88.2 s | 756 MiB |
| Distill Small, experimental | 700 × 1036 | 4.5 s | 25.1 s | 437 MiB |
| MoGe-2 ViT-S | 700 × 1036, 2400 tokens | 1.8 s | 43.1 s | 734 MiB |

The shorter Distill input changed normalized disparity by 0.009 on average on that input (95th percentile 0.041). The two Subject sizes produced materially different first-pass masks. A mobile quality option would need evaluation on silhouettes, thin structures and small subjects across the AI parity set.

Raw timings, SurfaceFlinger histograms and comparison sidecars are in the local baseline folder `2026-12-02-m11-investigation`.

## Implemented changes

- The shared drag preview now accepts a 320-pixel reduced long edge on constrained-memory devices. A 710-pixel fitted proxy can supply a 355-pixel drag image. The latency gate and user setting still choose when to display it.
- Depth releases the disparity model's input buffers before loading MoGe and encodes the borrowed ONNX output directly into the stored 16-bit disparity. The worker checks cancellation between models and again before camera fitting. A cancellation during Distill can save the entire second model run. An inference already in progress finishes its current model.
- Lens Blur gathered all three whole-image blur bins whenever any of them was active. At Blur amount 60 on a 3:2 photo the largest possible disc radius is 0.036 short edges. Bin 5 starts at 0.0625, so it has no contributing source anywhere. Its gather now clears its slabs directly, also removing stale values after a slider change. The cutoff leaves an extra fade width of margin. Reachable bins keep their original tap order, aperture and border handling.

## Matched device retest, 2026-12-02 to 2026-12-03

Both profiling APKs use revision `626e3c50`. The control used the committed source. The first patched APK included the reduced-preview change. Inspection of its packaged native library showed it still contained the control Lens Blur shader. The drag measurements below therefore isolate the preview change. Both fitted the same photo at 498 × 747. With the patch the M11 built a 249 × 373 interactive graph (18.7 MiB before effect-specific allocations). Each release of the slider returned to the fitted graph.

| Gesture | Control updates/s | Patched updates/s | Control GPU Output | Patched drag GPU Output |
| --- | ---: | ---: | ---: | ---: |
| Exposure | 23.3 | 45.1 | 28.4 ms | 7.4 ms |
| Shadows | 22.3 | 28.5 | 30.3 ms | 9.0 ms |
| Exposure with Bloom | 12.5 | 28.4 | 64.2 ms | 19.0 ms |
| Exposure with Relight | 7.9 | 23.4 | 106.8 ms | 28.1 ms |

Updates/s is the median of four two-second swipes. GPU Output is the median logged stage duration for the active drag graph. The control log also includes fitted updates just after release. These are batch completions, so they exclude time spent waiting for display presentation.

### Lens Blur

The control completed zero batches during each of four swipes at 498 × 747 with the 144 × 96 depth fixture. Its fitted Draft Output took 2.76–2.77 s and Final took about 28.5 s. The reduced preview with the original shader reached 1.8 updates/s on its first logged drag. Android displayed an “Application Not Responding” dialog later in that sequence. One 414 ms reduced pass spent approximately 274 ms gathering the whole-image blur bins.

The updated shader also checks each 8 × 8 output group's source region for front or back coverage before running its gather. The region includes the gather radius and an extra source texel on all sides for bilinear fill sampling. Empty groups clear all three slab layers. Groups with contributing pixels keep their original arithmetic.

For a separate comparison, both builds used the reduced preview and the same photo's generated disparity, normals, sky and camera. Each ran one two-second exposure swipe with Lens Blur at 60. The packaged native libraries were checked against both shader sources.

| Photo-derived depth | Original gather | Updated gather |
| --- | ---: | ---: |
| Reduced GPU Output, median of six batches | 372 ms | 339 ms |
| Completed updates/s during the swipe | 2.0 | 2.2 |
| Fitted Final GPU Output after release | 26.29 s | 17.51 s |

The fitted Final GPU time fell by 33% in this comparison. The displayed photo interior (536 × 812 screenshot pixels) matched byte for byte before the swipe. The remaining 17.5 s Final and roughly two drag updates/s make Lens Blur the next priority. Moving fitted refinement off the input thread is worth investigating alongside the cost of the blur bins that still have sources.

## Verification

- All four desktop Lens Blur export cases (depth, even, glow and plain) matched their existing PNGs byte for byte. Render parity also passed with a 0.01 ms GPU chunk target.
- Low and Medium depth AI parity matched the stored disparity, sky and both normal channels byte for byte, with zero reported relative camera error. A desktop run cancelled the public mask job after Distill opened its CPU session. The job returned “background task cancelled” and recorded only the Distill session. A fresh M11 run of the patched job on the 498 × 747 fitted source took 157.43 s and reached 1621 MiB sampled process RSS. Distill took 103.36 s and MoGe took 53.07 s.
- Formatting, workspace Clippy, workspace tests, architecture, migrations, dependency policy, JNI contracts and UI lint passed. Two checks failed identically on the unmodified control. The platform-condition count in `gpu/resources.rs` was 9 against a baseline of 6. The optional X-Trans denoise parity case exceeded its golden tolerance on the RTX 4070 Ti. The other 12 optional AI parity cases passed.

## Android input timeouts

Android retained six CalibRaw profiling ANR reports on the M11. Motion events waited five seconds for the NativeActivity input thread. In the traces with matching symbols, `android_main` was inside `advance_main_processing_stage → dispatch_defocus_over → WorkEncoder::submit_chunk → wait_for_submission`, waiting on a Mali Vulkan fence. The Java main looper was idle. This explains the measured Lens Blur freezes. The reports do not identify a saturation-only gesture or a Snapdragon 865+ trace.

On constrained devices the editor now gives the fitted graph to a render worker and displays a copy of the last completed frame. The worker paces submissions and waits for completion. Edits arriving meanwhile accumulate for the next render. The same ownership applies to fitted quality rebuilds and switching the fitted view between original and edited. A warm baseline stress run on the M11 completed 20 plain saturation drags without an Android timeout, so that run cannot establish the cause of the reported saturation-only freeze.

The old Lens Blur startup trace also shows a second full render immediately after installing the fitted size. A constrained-device rebuild now records that its new graph already renders the current edit. This skips the duplicate pass when opening the edited view and preserves the separate original-view request.

The control and first worker build each completed 20 plain saturation drags without an ANR. Both delivered about 42 completed preview updates/s across those drags (median). The first worker build still timed out when tapped during a Lens Blur refinement. The new Android trace showed the input thread blocked in Vulkan presentation (`QueuePresentKHR → queueBuffer → Fence::waitForever`) while the worker waited for a defocus submission. The original timing logs include a whole 63 × 94 workgroup gather. Empty and occupied bins share an estimate despite very different costs. The next build caps the Mali-G52 MC2 gather at 64 workgroups per band (at least one row) and makes paced workers wait for each of those gather bands before submitting more.

On December 4 the capped build visibly opened and closed the Light panel four times during the same fitted Lens Blur job. ADB screenshot capture finished 0.97–1.54 s after each tap, including the capture overhead. The worker was present before and after each capture. Before the gesture the 536 × 812-pixel photo interior matched the previous worker build byte for byte.

The M11 stayed in the same process, with zero new Android ANR events, through those taps and a second exposure drag during refinement. Final Output took 19.28 s for the first edit and 19.22 s for the queued edit. The second drag changed exposure to +0.74 but completed zero new preview batches while the first job owned the fitted graph. Once both jobs finished, the 536 × 812 photo interior matched a fresh render opened at +0.74 byte for byte. The previous uncapped shader comparison measured 17.51 s for a single refinement. The narrower bands trade some GPU throughput for touch responsiveness. A separate set of 20 plain RAW saturation drags completed at a median 42.0 updates/s without an ANR.

On a 1024 × 768 JPEG colour chart with no effects or masks, 20 further saturation drags completed without an Android timeout. The median was 44.5 completed preview updates/s with a 994 × 746 fitted preview. The available hardware was the M11. The Snapdragon 865+ report has no corresponding device trace or benchmark.

On December 22 the 1.6.1 code still timed out with a heavy edit of a 7028 × 4688 RAW (four masks, Glow, Fog, Lens Blur and Relight). Switching the lens correction rendered the whole edit on the UI thread for 4.1–5.4 s, and updating the AI results captured the mask source there for 11.6 s. Both, and every other render of the sharp previews, now run on a worker, and `FrameWatch` logs any part of a frame that holds the UI thread longer than 250 ms. The same actions then left input waiting for 8–35 ms.

Drags of that edit rendered the reduced preview on the UI thread, which left input waiting up to 440 ms (fitted) and 760 ms (zoomed). It now renders on a worker, in chunks without the wait after each gather band: that wait raised one reduced render to 3.3 s. Input then waited at most 95 ms fitted and 205 ms zoomed. The app and the preview share the GPU, so the photo followed an exposure drag less often than before: 1.9 instead of 3.5 updates/s fitted, and 0.6 instead of 1.4 zoomed.

## Memory while AI results update

On December 22 Android ended the 1.6.1 code for low memory 21 s after “Update AI results” on the heavy edit of the previous section, during the first run of the subject model. The models ran on the CPU. The first table samples `/proc/<pid>/status` and the Mali memory of the process every 0.6 s. All numbers are peaks in MiB. GPU memory is part of the RSS, and it can be neither swapped nor reclaimed. Available is the lowest `MemAvailable` of the system.

| Step | RSS before | Heap + swap before | GPU before | Available before | RSS after | Heap + swap after | GPU after | Available after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Editor idle | 1031 | 398 | 668 | 789 | 979 | 392 | 624 | 878 |
| Mask source capture | 1110 | 400 | 746 | 821 | 874 | 381 | 516 | 959 |
| Subject model loads | 1442 | 824 | 723 | 610 | 928 | 757 | 198 | 1076 |
| Subject model runs | 1927, killed | 1732 | 676 | 309 | 1718 | 1660 | 198 | 507 |
| Depth model | – | – | – | – | 1334 | 1284 | 198 | 752 |
| Object 1 | – | – | – | – | 1238 | 1181 | 198 | 890 |
| Object 2 | – | – | – | – | 1245 | 1188 | 198 | 792 |
| Preview rebuilt | – | – | – | – | 1070 | 439 | 807 | 883 |

Before, the peak was still rising: the app was killed 10 s into the first of two passes, holding 2398 MiB of RSS and swap, after Android had ended 18 other apps. After, both passes, the depth model and both objects finished in 158 s with at most 1872 MiB of RSS and swap. It also finished in one run each of two earlier builds of this change. In the three runs Android ended four, seven and no apps in the background.

Three things held the memory:

- **The preview graphs.** The fitted, reduced and navigation graphs of this edit keep about 400 MiB beside the model. They are now released while content jobs run and memory is short, and built again once at the end ([Memory for AI models](ARCHITECTURE.md#memory-for-ai-models)). With this change alone the first pass finished, and the app was killed in the second one, 67 s after the tap, at 1993 MiB of heap and swap. A worker allocates the new graph: on the UI thread that took up to 0.26 s.
- **The heap.** Android has every app's allocator keep freed pages for up to a second (`mallopt(M_DECAY_TIME, 1)` in the zygote). ONNX Runtime runs without its arena here and frees and allocates tensors between nodes, so the kept pages pile up on top of the tensors in use. AI jobs now return freed pages at once (`PromptHeapRelease`).
- **Half-empty GPU blocks.** wgpu allocates device memory in blocks of 128 MiB and more by default. After the graphs were released 411 MiB of GPU memory stayed allocated. With small blocks (`MemoryHints::MemoryUsage`) 128–198 MiB stay.

A separate program ran the models with the app's ONNX Runtime library and options (CPU, two threads, no arena, no prepacking) and, for BiRefNet, both allocator settings. Its outputs matched bit for bit.

| Model and pass | Heap + swap peak, pages kept | Heap + swap peak, returned at once | Time, pages kept | Time, returned at once |
| --- | ---: | ---: | ---: | ---: |
| BiRefNet Medium, first | 1930 MiB | 1282 MiB | 46.9 s | 50.9 s |
| BiRefNet Medium, second | 2233 MiB | 1283 MiB | 51.7 s | 45.3 s |
| DA3Metric-Large, Low | – | 912 MiB | – | – |
| SAM 2.1 Tiny encoder | – | 787 MiB | – | – |

The results are unchanged. The old code finished an edit of the same photo with only the depth and object masks, and every pixel of its depth, sky, normals and two object masks equals the new code's. It never finished the subject mask, not even as the only mask without effects, so for that one the evidence is the same captured source and the matching model outputs above. After the update the photo (1200 × 500 screenshot pixels) matched a fresh open of the saved edit byte for byte. No run of the final build logged `UI thread held for`, including one that left the app during the model, returned, cancelled and dragged exposure.

## AI mask speed

On December 23 the AI masks were timed again with GPU AI off in Settings, the state the tablet was in. Most of the wait is loading and running the model. Phones unload a model after its job, so every mask loads it again.

"Before" is the previous build, for Subject from its log of December 22 on the same photo. "After" has the session settings below, "folded" also the [models with folded constants](#models-with-folded-constants). The model's time includes loading it.

| Mask, model | Model before | Model after | Model folded | Job before | Job after | Job folded |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Subject Medium, BiRefNet 1024 | 57.1–68.5 s | 36.7–43.3 s | 29.5–33.0 s | 59.0–70.6 s | 38.5–45.2 s | 30.4–33.7 s |
| Object Low, SAM 2.1 Tiny | 23.1 s | 15.7–16.4 s | 12.5–13.4 s | 24.3 s | 16.5–17.3 s | 12.8–13.7 s |
| Sky Low, SkySeg | 6.7 s | 4.6 s | – | 7.7 s | 5.7 s | – |
| Depth Low, DA3Metric-Large | 44.3–44.5 s | 27.8–29.0 s | – | 49.1–49.7 s | 32.3–33.7 s | – |

Before the folded models, "Update AI results" on the heavy edit of the previous section (subject, depth, two objects) took 107 s with at most 1813 MiB of RSS and swap and 441 MiB available. Android ended two background apps. The 158 s of the previous section are not comparable: that run needed two subject passes, this one, with the photo tilted slightly, needed one. No run logged `UI thread held for`.

Two session settings changed (`ConstrainedCpuSessions` in calibraw-ai):

- **Threads.** The RAM limit held devices below 6 GiB to two threads. On the Helio G88 the six Cortex-A55s have half the capacity of the two A75s (`cpu_capacity` 516 and 1024), so eight threads finish sooner than two on the fast cores alone. The SAM encoder ran slower with six or seven threads than with eight.
- **Weight packing.** Without prepacking, ONNX Runtime packs the constant weights for its matrix kernels on every run. ONNX Runtime frees each original once it is packed, and with freed pages returned at once (`PromptHeapRelease`) the peak does not grow.

A separate program ran the models with the app's ONNX Runtime library on the CPU, without arena and with freed pages returned at once:

| Model | 2 threads, no packing: run, peak RSS | 8 threads, packing: run, peak RSS |
| --- | ---: | ---: |
| SkySeg | 5.9 s, 408 MiB | 3.3 s, 409 MiB |
| SAM 2.1 Tiny encoder | 17.3 s, 834 MiB | 9.1 s, 831 MiB |
| BiRefNet 768 | 24.6 s, 874 MiB | 13.5 s, 870 MiB |
| BiRefNet 1024 | 41.8 s, 1316 MiB (December 2) | 22.6–24.0 s, 1315–1330 MiB |

**Quality.** The object mask of the new build equals the old build's pixel for pixel. The model outputs differ by rounding only: at most 0.00014 in BiRefNet 768's logits, 0.00001 in SAM's features and 0.0000003 in SkySeg's sky probability on a photo with 29% sky. The thresholded masks of BiRefNet 768 and SkySeg are identical.

In the app the fastest measured BiRefNet 1024 run took 27.2 s without loading, about 5 s longer than in the separate program. During the model the progress dialog's animation keeps the UI thread, SurfaceFlinger and the Mali driver busy for about half a core. In the slowest run (34.1 s) Android ended 19 background apps while the model loaded and ran.

### Models with folded constants

BiRefNet's 14,780 nodes and SAM's 2,720 are mostly shape arithmetic and tables that ONNX Runtime computes on every load. `packaging/models/fold_graph.py` computes them once and stores the result; the app downloads those files since December 24. The separate program loaded and ran them on the tablet:

| Model | Load, before | Load, folded | Run, before | Run, folded | Peak RSS | File size |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| BiRefNet 1024 | 10.2 s | 2.9–3.6 s | 22.6 s | 23.2 s | 1231 instead of 1315 MiB | 244 instead of 224 MB |
| BiRefNet 768 | 8.7 s | 3.5 s | 13.0 s | 12.9 s | – | 215 instead of 205 MB |
| SAM 2.1 Tiny encoder | 4.5–4.8 s | 0.9–1.5 s | 9.3–9.6 s | 9.0–9.3 s | 790 instead of 836 MiB | 134 instead of 109 MB |
| Big-LaMa | 20.7–21.1 s | 1.8 s | 21.5 s | 17.5–18.0 s | 523 instead of 548 MiB | 209 instead of 208 MB |

Big-LaMa had 17,480 nodes and has 3,024. It stays loaded while the Retouch panel is open, so only the first fill waits for the load. In the app the model time of the first fill, load included, fell from 45.8–48.1 to 22.8 s on the tablet.

On the tablet BiRefNet 768's output is identical and SAM's features differ by at most 0.00001. 4 of Big-LaMa's 786,432 output values round to another 8-bit value. On the desktop CPU the subject and object parity cases are bit-identical.

The script switches ONNX Runtime's operator fusions off, so the files keep the published operators and Windows can still run the SAM encoder unfused (`sam_encoder_cpu_needs_unfused_graph`). Files with the fusions stored loaded 0.6 s (BiRefNet) and 0.1 s (SAM) sooner.

On the desktop GPU (RTX 4070 Ti, WebGPU) BiRefNet no longer cuts its patches on the CPU:

| Model time with loading, desktop GPU | Before | Folded |
| --- | ---: | ---: |
| Subject Low (float16) | 2.6 s | 0.9 s |
| Subject Medium | 2.7 s | 1.1 s |
| Subject High | 3.4 s | 1.2 s |
| SAM 2.1 Tiny encoder | 1.2–1.3 s | 0.4 s |

Subject Low's float16 file is converted from the folded float32 one. Its output equals the previous file's on the CPU and the GPU.

Big-LaMa's load fell from 7.4 to 1.1 s on the desktop GPU (ONNX Runtime 1.31.1) and from 4.5 to 0.33 s on the desktop CPU (1.30.0). Its GPU peak rose from 805 to 865 MiB.

The HQ-SAM encoder (Object Medium and High) is not folded. On the tablet, folding cut its load from 14.7 to 9.0 s, but its run takes about 49 s either way, so a mask would take 9% less time. On the desktop it saved 1.2 s on the GPU and 1.4 s on the CPU. The new download would be 889 MB.

Limited to two cores of the desktop's Ryzen 7 5700X3D, the models took:

| Model time with loading, two cores | Before | Folded |
| --- | ---: | ---: |
| Subject Low, CPU | 2.9–3.3 s | 1.9–2.0 s |
| Subject Medium, CPU | 4.2–4.6 s | 3.2 s |
| SAM 2.1 Tiny encoder, CPU | 1.9 s | 0.9 s |
| Subject Low, GPU | 2.6–2.7 s | 0.9 s |
| Subject Medium, GPU | 2.8 s | 1.1 s |

No integrated GPU has been measured.

### One SAM load per object job

An object whose mask reaches the edge of its crop runs again on a larger crop, up to three times. Phones unloaded the encoder and the decoder after each run, so each crop loaded both again. The job now keeps its CPU sessions until it ends (`SamSessions`). An object with three crops loaded each model once instead of three times, 1.8 s instead of 4.5 s of loading with the folded encoder. The decoder beside the encoder raised the app's peak from 1768 to 1805 MiB.

### Tried and not used

- **fp16 BiRefNet 768 on the CPU:** 15.6 s, slower than float32, and its mask overlaps the float32 one by 0.965 (IoU).
- **ONNX Runtime with NCHWc convolutions:** SkySeg fell to 2.6 s, but BiRefNet 1024 rose to 25.2 s and 1549 MiB.
- **8-bit MatMul weights:** SAM ran in 7.4 s (18% less) with features off by 1.7–4% (relative RMS), BiRefNet 768 in 11.8 s with an IoU of 0.9975. It needs extra model files for the CPU only.
- **Spinning threads and dynamic block sizes:** no gain.
