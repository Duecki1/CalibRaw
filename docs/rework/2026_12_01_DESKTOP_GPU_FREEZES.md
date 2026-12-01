# Desktop freezes during RAW open and zoom

Investigated on 2026-12-01 at commit `4af76808`. The two reports describe different symptoms. The Windows reporter saw a reboot on RAW open and had seen driver resets previously. The Linux reporter reproduced a freeze on Intel Arrow Lake-P with i915 by zooming with FerrumPix and RapidRAW open. The same photo and zoom worked with CalibRaw alone. Neither report supplies a crash dump or a memory reading at the time of failure. [Linux issue 176](https://github.com/Duecki1/CalibRaw/issues/176)

The strongest application-side candidates are overlapping GPU allocations and repeated graph construction after an allocation error. On the first RAW of a fresh launch, the fitted graph and its fallback path are relevant. On subsequent zooms or photo switches, the lifetime of the previous graph also matters.

## Windows allocation checks

The normal RAW graph computes a resource plan before it creates its textures. Its admission limit on Windows is `u64::MAX`. The live system-memory check is compiled only on Linux, and the Windows available-RAM query returns `None`. This lets an ordinary fitted preview or detail crop proceed to the driver even when the estimated allocation exceeds current headroom. The optional full-resolution preview has a separate DXGI preflight that does not cover these paths. [Graph construction](../../crates/calibraw-gpu/src/pipeline/gpu/construction.rs) · [Admission](../../crates/calibraw-gpu/src/pipeline/gpu/resources.rs) · [System memory](../../crates/calibraw-core/src/system_memory/mod.rs) · [Full-resolution preview](../../crates/calibraw-ui/src/app/full_resolution.rs)

A tracked Windows policy describes a process limit and a live DXGI check. The memory module does not declare it, its initializer has no caller, and it imports DXGI types absent from the compiled implementation. Both the unreferenced file and the module declaration were checked at `v1.5.1` and at the audit commit. Enabling it would require reconciling its interfaces and exercising its behavior. [Policy](../../crates/calibraw-gpu/src/memory/policy.rs) · [Compiled module](../../crates/calibraw-gpu/src/memory/mod.rs) · [DXGI query](../../crates/calibraw-gpu/src/memory/dxgi.rs)

## Linux shared memory

On an integrated or software adapter, each reservation is compared with half of Linux `MemAvailable`. For a graph, this check uses its persistent bytes. The plan also calculates transient bytes and a safety margin, but compares that peak with the unlimited desktop ceiling. Several graphs or effects can therefore pass individually before the driver backs them with physical pages. There is no aggregate desktop limit in this path. This is a plausible contributor under contention. Issue 176 contains no GPU budget, allocation failure, or kernel hang capture to establish causation. [Reservation and plan](../../crates/calibraw-gpu/src/pipeline/gpu/resources.rs)

## Zoom graph lifetime

When an existing crop cannot be reused, desktop keeps its graph while a worker builds and renders its replacement. The fitted graph also stays resident. On memory-constrained platforms the code already releases the incompatible graph and displays a separate copy of the last rendered crop. Applying that ownership rule on desktop would remove one avoidable peak during repeated zoom or pan. The first zoom after opening a photo has no previous crop to retire. [Detail replacement](../../crates/calibraw-ui/src/app/processing_export/preview/detail.rs) · [Crop ownership](../../crates/calibraw-ui/src/app/preview_state.rs)

## Opening the next RAW

On desktop, switching photos moves the previous fitted pipeline into the load worker. The worker keeps it through decode and borrows it to obtain an owned program template. The old pipeline is still in scope when the new graph is allocated. Retaining the template alone would allow the first photo's textures and buffers to be released earlier while preserving program reuse. This applies when switching photos or reloading one. It cannot explain a reboot on the first photo of a fresh launch. [Document switch](../../crates/calibraw-ui/src/app/lifecycle/documents.rs) · [Load and graph creation](../../crates/calibraw-ui/src/app/lifecycle/document_load.rs)

## Repeated work after a failure

- **RAW open.** If constructing a fitted graph with a cached program template returns any error, the caller retries construction through the compilation path. This includes errors from resource admission, texture allocation, or device loss. Recompiling programs cannot make an unchanged allocation fit. The fallback needs to distinguish an incompatible template from a resource or device error. [Fitted graph construction](../../crates/calibraw-ui/src/app/lifecycle/document_load.rs)
- **Zoom.** A crop-render failure drops the lent graph and schedules another attempt after one second plus the zoom idle delay. With the view stationary, zoom still active and no usable crop, the same allocation can repeat while the pressure persists. Keep the fitted image available and suppress retries for the failed request until the view, quality, memory conditions or user action changes. [Detail retry and its scheduling](../../crates/calibraw-ui/src/app/processing_export/preview/detail.rs)

Both behaviors are present at the audit commit and in the tagged 1.5.1 source. The unlimited desktop ceiling was also present in 1.5.0. Commit `f1b350b5` added the Linux per-reservation check after 1.5.1. The repository's earlier GPU investigation also identified the uncompiled Windows policy. [Previous investigation](GPU_WORKLOAD_STABILITY_PLAN.md)

The nested RAW-open fallback can attempt the same graph **up to four times**. With an explicit template and a matching prewarm cache, the caller tries the explicit template once. Then `new_reusing` tries the cached template before and after taking its build lock, and finally builds without the template. The inner attempts turn every error into `None`. This is a count of reachable attempts for a persistent failure. Neither report supplies an attempt count. [Cache lookup and construction](../../crates/calibraw-gpu/src/pipeline/gpu/construction.rs)

## Size of the allocations

I called the built library's `RawGpuPipeline::preview_admitted_bytes(width, height, CfaKind::Bayer, 4)` for the dimensions below. These estimates include the graph's transient peak and safety margin. They describe a Bayer mosaic with four mask layers. A binned or raster source, mask atlas size, actual driver residency, and the number of simultaneous graphs can change the result. [Estimator](../../crates/calibraw-gpu/src/pipeline/gpu/preview_budget.rs)

| Graph dimensions | Planned peak for one graph |
| --- | ---: |
| 2048 × 1365 | 274.8 MiB |
| 2560 × 1440 | 343.6 MiB |
| 3072 × 2048 | 544.8 MiB |
| 4096 × 2731 | 922.9 MiB |
| 4096 × 4096 | 1354.8 MiB |

A settled desktop zoom can use a native mosaic crop up to 4096 pixels on its longest edge if the view and quality conditions allow it. The displayed crop has a separate RGBA8 copy, and enabling clipping creates another RGBA8 texture for each displayed size. Each 4096 × 4096 RGBA8 texture alone costs 64 MiB before allocator overhead. These display allocations sit outside the processing graph reservation. [Native crop selection](../../crates/calibraw-ui/src/app/processing_export/preview/detail.rs) · [Displayed crop texture](../../crates/calibraw-ui/src/app/preview_texture.rs) · [Clipping composite](../../crates/calibraw-gpu/src/pipeline/gpu/clipping.rs)

## Other pressure and diagnostic limits

- The Windows DXGI helper matches on PCI vendor and device IDs and returns the first match. Two identical adapters have the same IDs and can have different budgets. The optional full-resolution check can therefore read the wrong adapter on such a machine. It is disabled by default. A budget used for admission should identify the actual rendering adapter or handle ambiguous matches. [DXGI enumeration](../../crates/calibraw-gpu/src/memory/dxgi.rs) · [Default settings](../../crates/calibraw-ui/src/performance_settings.rs)
- The main compute path already breaks supported passes into bands, paces workers, and ends submission after a failed wait. Its 100 ms chunk target is an estimate. Its deque of up to 12 in-flight submissions belongs to each graph, so the bound gives no machine-wide guarantee when other graphs or applications use the GPU. Neither report identifies a long-running shader. [Work submission](../../crates/calibraw-gpu/src/pipeline/gpu/work.rs) · [Per-graph state](../../crates/calibraw-gpu/src/pipeline/gpu.rs)
- The quoted i915 message comes from the display pipe update path. Upstream emits it when a vertical blank boundary passes during a display register update. It records display timing. Its timestamp and surrounding kernel events are needed to connect it to this freeze. [Upstream Intel display driver](https://github.com/torvalds/linux/blob/v6.12/drivers/gpu/drm/i915/display/intel_crtc.c#L629-L638)
- CalibRaw writes session diagnostics through a bounded background queue. A suddenly frozen machine can lose its final entries. Desktop stores the logs in the `diagnostics` directory beside performance settings. The previous boot's kernel journal and the app's `session.log` or rotated logs can still contain evidence even when the redirected terminal file is empty. [Desktop initialization](../../crates/calibraw-ui/src/platform/desktop/entry.rs) · [Log persistence and rotation](../../crates/calibraw-core/src/diagnostics.rs)

## Priorities and verification

1. Retain the compiled programs and displayed crop while releasing superseded graphs before allocating replacements. Verify that switching between two RAWs and changing zoom no longer overlaps old and new graph reservations, and that zoom keeps displaying the last completed crop until the replacement is ready.
2. Propagate allocation and device errors through both cache-reuse layers. Verify with a deterministic refused allocation that one RAW open makes one failed request and a stationary zoom waits for a meaningful change before retrying.
3. Enforce the planned peak at graph admission using the active adapter's live budget. On shared-memory devices also account for other reservations and system headroom. Verify with a small injected budget, including concurrent builds, without inducing system memory exhaustion.
4. Correlate existing incident evidence before assigning a machine-level cause. For Linux, inspect the previous boot's kernel log around the freeze (`journalctl -k -b -1` when retained) for i915 engine hangs, resets and OOM events. For Windows, the GPU model, driver, active graphics backend, System event timestamps and an existing bugcheck or live-kernel dump would distinguish several hypotheses. Kernel-Power event 41 by itself records an unexpected restart. [Microsoft's event 41 guidance](https://learn.microsoft.com/en-us/troubleshoot/windows-client/performance/event-id-41-restart)

The available host was Linux with an NVIDIA RTX 4070 Ti. Verification covers source paths, release history and execution of the memory estimator. The affected Intel/Mesa configuration, Windows machine, triggering files and kernel dumps were unavailable. The root cause of each incident remains open.
