# Lenovo Tab M11 editor performance

## Device and method

Measured on 2026-12-02 over ADB on a Lenovo TB330FU, Android 15, Mali-G52 MC2, 3814 MiB RAM. The release-optimized profiling APK embedded revision `c00eeeb7`. The rendering shaders and interactive-preview threshold were still the same in `4cd29707`. The profiling app used a separate library with a copy of the benchmark RAW `DSC03335.ARW`. The High fitted preview was 474 × 710. GPU stage timestamps were enabled.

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

## Changes under verification

- The shared drag preview now accepts a 320-pixel reduced long edge on constrained-memory devices. A 710-pixel fitted proxy can supply a 355-pixel drag image. The latency gate and user setting still choose when to display it.
- Depth releases the disparity model's input buffers before loading MoGe and encodes the borrowed ONNX output directly into the stored 16-bit disparity. The worker checks cancellation between models and again before camera fitting. A cancellation during Distill can save the entire second model run. An inference already in progress finishes its current model.
- Lens Blur gathered all three whole-image blur bins whenever any of them was active. At Blur amount 60 on a 3:2 photo the largest possible disc radius is 0.036 short edges. Bin 5 starts at 0.0625, so it has no contributing source anywhere. Its gather now clears its slabs directly, also removing stale values after a slider change. The cutoff leaves an extra fade width of margin. Reachable bins keep their original tap order, aperture and border handling.

## Device retest

The patched profiling build uses revision `626e3c50` plus the changes above. Its editor fits the same photo at 498 × 747. The device built a 249 × 373 interactive graph (18.7 MiB) and used it on all four exposure drags. They completed 36–45 preview batches per second. A control build from the same revision is being measured at the same viewport.

The four Bloom drags completed 27–29 preview batches/s, and the four Relight drags completed 22–24. The steady reduced GPU Output medians were 19.0 ms and 28.1 ms respectively. The four Lens Blur export cases (depth, even, glow and plain) matched their existing desktop PNGs byte for byte. Low and Medium depth AI parity matched the stored disparity, sky and both normal channels byte for byte, with zero reported relative camera error.
