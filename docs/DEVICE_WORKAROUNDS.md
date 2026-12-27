# Device and driver workarounds

Every place where CalibRaw behaves differently because of a specific GPU, driver, phone or tablet. Keep this list current: add a row in the same change that adds a workaround, and remove it when the code goes.

Rules (see also [Shader stability](DEVELOPMENT.md#shader-stability)):

- Scope a workaround to the adapter and driver revision with evidence. Do not widen it to a whole vendor.
- Record the device, driver, symptom and how it was checked, in the code comment and here.
- Keep numerical output unchanged. A workaround changes how work is cut up or written, not what it computes.
- Find the code by symbol; line numbers go stale. `grep -rn "0x13b5\|0x1010\|0x5143\|Adreno\|Mali-\|PowerVR" crates` finds most of it.

## 1. Keyed on the adapter at run time

These only run on the GPU and driver named. Everything else takes the normal path.

| Where | Matches | Effect | Evidence |
|---|---|---|---|
| `driver_workgroup_limit` in `crates/calibraw-gpu/src/pipeline/gpu/work.rs` | Vulkan, Arm (`0x13b5`), `Mali-G68` or `Mali-G77 MC9`, driver `r32p1` | Bands of at most 256 workgroups (`PROBE_WORKGROUPS`), for banded passes and for export geometry and output finishing (`separate_dispatch_workgroups`) | Samsung SM-A336B and Xiaomi 11T lost the device exporting an X100V photo with adaptive bands |
| `driver_workgroup_limit`, same file | Same GPUs, driver `r38p1` | Bands of at most 2048 workgroups (`MALI_R38P1_WORKGROUPS`) | Galaxy Tab S9 FE (SM-X510, Android 16): `ERROR_DEVICE_LOST` in the RAW preview and in export capture deconvolution with a Sony ILCE-7M2 ARW. 8192 still lost the device, 4096 passed, 2048 chosen for margin ([#259](https://github.com/Duecki1/CalibRaw/pull/259)) |
| `PassWork::for_entry` in `work.rs`, `pace_each_band` | Vulkan, Arm, device `0x74021000`, entry `gather_defocus` | Each band is submitted on its own, capped at 64 workgroups | Lenovo Tab M11 (Mali-G52 MC2, per the code comment): cheap empty blur bins trained the estimator to send 63 x 94 groups at once, which held presentation for seconds |
| `PassWork::for_entry` in `work.rs`, `max_band_workgroups` | Vulkan, Imagination (`0x1010`), device `0x35010101`, driver info `25.1@6715691`, entry `build_styled_glow_map_level` | Bands of at most 256 workgroups | Redmi 24094RAD4G (PowerVR BXM-8-256): two 48x5 map bands finished, then the adaptive 48x26 dispatch stalled until the driver reset the GPU |
| `several_creative_effects_render_generic` in `crates/calibraw-gpu/src/pipeline/gpu/effect_programs.rs` | Qualcomm vendor IDs `0x5143` (Vulkan) or `0x4d4f4351` (Direct3D 12), or a name containing `adreno`; also every Android and iOS device but Arm's (`0x13b5`) | A set of several per-slot creative effects renders with the program that holds every effect, instead of a program specialised for the set | Adreno's compiler builds the specialised loop far worse (measured on an Adreno 830). A Mali-G710 (Pixel 7 Pro) runs the specialised program a quarter faster; PowerVR, Xclipse and Apple were not measured |
| `ISOLATE_DESCRIPTOR_POOLS_PER_LAYOUT` in `vendor/wgpu-hal/src/vulkan/adapter.rs` and `descriptor.rs` | Vulkan, Arm proprietary driver (`vk::DriverId::ARM_PROPRIETARY`, `libGLES_mali.so`) | Each `VkDescriptorSetLayout` gets its own descriptor pool bucket (lazily allocated from 4 sets) so every pool using a layout is destroyed before `vkDestroyDescriptorSetLayout` | Pixel 8 Pro (Android 17, GrapheneOS 2026121601, MTE enabled) crashed with `SEGV_MTESERR` in `gfx::descriptor_set::is_compatible_with_layout` during `vkAllocateDescriptorSets`; Pixel 7 Pro (`CP4A.261205.008.B2/2026121601`) `libGLES_mali.so` disassembly confirmed `free_descriptor_set` drops the layout refcount without clearing the cached `hal::descriptor_set_layout*` on freed pool entries |
| `gpu_ai_supported` in `crates/calibraw-ai/src/config.rs` | Android: every GPU but an Adreno 829 (Snapdragon 8 Gen 5) or a higher model number, by the name the driver reports (`Adreno (TM) 830`); laptop Adrenos (`X2-85`) count as others | GPU AI is off and its experimental setting is hidden. A list of GPUs to allow, not of ones that fail (tested on the Adreno 830 of a Galaxy S25 Ultra), because a compiler crash ends the app before a session can fall back to the CPU | Galaxy S24 Ultra (Adreno 750, Android 17, CalibRaw 1.6.1): `libllvm-qgl.so` crashed in `vkCreateComputePipelines`, called by Dawn in ONNX Runtime 1.30.0, with the same 14 driver frames as [LiteRT-LM #3867](https://github.com/google-ai-edge/LiteRT-LM/issues/3867). Pixel 7 Pro (Mali-G710, Android 17, [ONNX Runtime #34104](https://github.com/microsoft/onnxruntime/issues/34104)): disabling Dawn's `use_spirv_reconvergence_mode` fixed MatMul/Conv/SkySeg/RF-DETR/Denoise/DA3Metric/SAM 2.1 device loss, confirming the toggle as the root cause; however BiRefNet still lost the device and Mali-G710 WebGPU ran slower with 2x–4x higher RAM than 4-core CPU, so Mali-G710 stays CPU-only |
| `webgpu_unreliable_on_adapter` in `crates/calibraw-ai/src/placement/quirks.rs` | Vulkan, Intel (`0x8086`), device `0x9a49` (`Intel(R) Iris(R) Xe Graphics (TGL GT2)`), Mesa ANV (`Intel open-source Mesa driver`) | WebGPU AI is skipped and AI sessions run directly on the CPU (also keeping Subject Low on float32 instead of float16) | Core i5-1135G7 / TigerLake-LP GT2 (7.6 GiB RAM, Mesa 26.2.6-arch3.1 ANV, ONNX Runtime 1.30.0 WebGPU plugin 0.4.0): RF-DETR-Seg Medium hung the GPU (`i915: Resetting rcs0`, `VK_ERROR_DEVICE_LOST`) in every buffer cache mode and crashed `libvulkan_intel.so` on teardown; SAM 2.1 Tiny and HQ-SAM 2 decoders hung in `disabled` mode; BiRefNet 768 (fp32/fp16) and Big-LaMa 512 produced non-deterministic corrupted outputs (BiRefNet IoU 0.002–0.22 vs CPU, Big-LaMa max diff 134–146/255) even with `ANV_DEBUG=sync`; DA3Metric-Large corrupted in `bucket` mode and exhausted system RAM in `disabled` mode; Greycard Fast, SkySeg and Big-LaMa ran slower with 2.3x–10x higher RAM than CPU |

## 2. Keyed on the platform, found on a device

Applies to every device of that kind. The device named is where the problem was seen.

| Where | Applies to | Effect | Evidence |
|---|---|---|---|
| `compile_threads` in `crates/calibraw-gpu/src/pipeline/gpu/program_compile.rs` | Android and iOS (`memory::PHONE_OS`) | One shader compile thread | Parallel compiles on phone drivers are not measured, and each compile holds driver memory |
| `MOBILE_EXPORT_AVAILABLE_MEMORY_DIVISOR` in `crates/calibraw-gpu/src/pipeline/gpu/preview_budget.rs` | Mobile export | Export tile is at most a sixteenth of the memory the system has available | A Mali-G57 phone lost its device near the end of an export with a 448 MiB tile sized from total RAM |
| `AVAILABLE_MEMORY_DIVISOR` in `crates/calibraw-gpu/src/pipeline/export/raw_stage_store.rs` | Every export | The kept RAW-stage scene, and the kept creative input, each take at most an eighth of the available memory, else they go to a staging file or, on a computer that uses none, the RAW stage runs again | Redmi 24094RAD4G (PowerVR BXM-8-256): an export ended without an error 21 tiles into a 24-tile tone prepass |
| Staging file and `calibraw-export-scene-read` / `-write` threads in `raw_stage_store.rs` | Exports that do not fit in memory: all on phones, and on a computer those with a full-image map on a GPU without its own memory | Read ahead and write behind on their own threads | Lenovo Tab M11 (re-running the RAW stage per tile costs about 0.9 s per tile); Pixel 7 Pro (writes took about 2.4 s of a 10.5 s prepass) |
| `crates/calibraw-gpu/src/memory/dxgi.rs` | Windows | Adapter memory comes from DXGI, matched by PCI vendor and device ID | Of two identical GPUs the first DXGI lists is used |

## 3. Written around a driver bug, for every device

These are not run-time checks. The code is written so the bug cannot trigger anywhere, and the numbers do not change. Do not "simplify" them back without testing the named driver.

| Where | Driver | What is avoided | Why |
|---|---|---|---|
| `no_handle_arguments` in `crates/calibraw-gpu/src/pipeline/gpu/layout_contract_tests.rs`, and `crates/calibraw-gpu/src/shaders/tone_analysis.wgsl` | Mali-G710, r54p3 (Pixel 7 Pro) | Passing a texture or sampler to a WGSL function | Valid SPIR-V, but the driver crashes in `vkCreateComputePipelines` and no error scope can catch it |
| `FOOTPRINT_MIN_FLIP` in `crates/calibraw-gpu/src/shaders/geometry_resample.wgsl` | Adreno 642L, compiler EV031.35.01.12 | `atomicMax` on values of 2^31 and above | The driver orders `u32` atomics as signed, so every footprint inverted |
| `crates/calibraw-gpu/src/shaders/highlights.wgsl` (highlight reconstruction) | Adreno 830 | A bool vector indexed at run time | The Vulkan compiler crashes. One call per colour with the shares as floats |
| `crates/calibraw-gpu/src/shaders/common.wgsl` and `effect_wgsl.rs` | Adreno 830 | `switch` in per-pixel loops | Several times slower (73 ms against 19 ms per megapixel for one Glow). Comparisons instead |
| `mask_rows` in `common.wgsl` | Adreno 830 | Reading the mask slots as `array<MaskData>` | About 30 ns per field read. Bound as rows of 16 bytes |
| `crates/calibraw-gpu/src/shaders/xtrans/markesteijn.wgsl`, `crates/calibraw-gpu/src/shaders/mask_effects/defocus.wgsl` | Adreno | Arrays and computed component indices | The compiler produces code up to a thousand times slower |
| `needs_creative_pass` in `crates/calibraw-gpu/src/pipeline/gpu/params.rs` | Adreno | Running the creative pass when nothing in it changes the image | Even the copy costs as much as all other passes together |
| `crates/calibraw-gpu/src/pipeline/gpu/wait.rs` | Android PowerVR BXM (Redmi) | One long blocking wait | The driver returns from a maximum-timeout wait before the work is done, so waits are polled in 100 ms slices |
| Parallel row reads in `crates/calibraw-gpu/src/pipeline/gpu/readback.rs` | Mali-G710 (Pixel 7 Pro) | One core reading mapped GPU memory | The memory may be uncached, and one core reads only a few hundred MB/s |

The fallback of `render_geometry_output` in `crates/calibraw-gpu/src/pipeline/export/geometry_output.rs` is a run-time check, but for every device: where `output_finish.wgsl` finds a pixel that is NaN or infinite, the CPU finishes the export. An Adreno 610 (HONOR ELN-W09, Android 13, driver of 2022-02-18, compiler EV031.32.02.17) failed sRGB exports with a crop that way, while the same photo exported as Rec.2020, which the CPU finishes ([#245](https://github.com/Duecki1/CalibRaw/issues/245)). What its compiler gets wrong is not known.

## 4. Sizing that came from a device

- `CHUNK_TARGET` (100 ms) in `work.rs` is a twentieth of Adreno's two-second limit.
- `PROBE_WORKGROUPS` (256) in `work.rs` comes from the slowest pass seen (X-Trans homogeneity, Adreno 830, over 4 microseconds per pixel). Half a megapixel bands lost the device.
- The AI run-time references in `crates/calibraw-ai/src/suitability.rs` are measured on an RTX 4070 Ti (desktop) and a Pixel 7 Pro (phone). Mali-G710 GPU times there are estimates.

## Open

- The Mali `r32p1` and `r38p1` limits are separate arms of one function. A later Mali revision (`r39p0` and up) gets adaptive bands until it is reported and measured.
- The M11 and Redmi rows in section 1 rely on adapter IDs and a driver info string. Record the adapter name beside the hex IDs when adding a row, so the match can be read without decoding them.
